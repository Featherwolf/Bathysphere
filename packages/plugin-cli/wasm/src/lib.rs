// SPDX-License-Identifier: MIT
//! bathys-proto's manifest rules for `bathys-plugin validate`, compiled to `wasm32-wasip1`.
//!
//! SPEC §3.2: `bathys-plugin validate` runs the bathys-proto validator compiled to wasm, not a
//! JavaScript copy, so Rust `regex` syntax (launch-option `values`), NFKC folding (reserved names),
//! the Unicode tables and every cross-field rule are checked exactly as hostd checks them at
//! install.
//!
//! The interface is one JSON request in, one JSON response out ([`run`]), exported over a tiny C ABI
//! (`bp_alloc`, `bp_free`, `bp_run`) that the CLI's loader (`src/proto.ts`) drives:
//!
//! | `op` | request | response |
//! |---|---|---|
//! | `manifest` | `{text}` | `{ok, issues, summary?}` |
//! | `package` | `{text, files: [path]}` | as `manifest`, plus `Missing` issues for package paths not in `files` |
//! | `tables` | `{}` | `{hostApiVersion, permissions, methods, events, widens, pluginCallable, hostInternalEvents}` |
//! | `text` | `{name?, authors?: [string]}` | `{name?: {reserved, highlyRestrictive}, authors: [{reserved, highlyRestrictive}]}` |
//! | `instructions` | `{commands: [string]}` | `{results: [{adminReason, unparseable, runsCode}]}` |
//! | `rules` | `{control?: [string], patterns?: [{pattern, value}]}` | `{control: [bool], patterns: [bool \| null]}` |
//! | `elements` | `{plugin, tree}` | `{ok: true, tree, css: [bytes, rules], dropped}` or `{ok: false, pointer, message}` |
//! | `css` | `{plugin, text}` | `{ok: true, text, rules, dropped}` or `{ok: false}` (over §6.9's limits) |
//!
//! `elements` and `css` are hostd's element-tree and stylesheet checks (§6.8, §6.9) for
//! `bathys-port-check`: `dropped` lists `[kind, where]`, the first of each kind, as hostd logs them.
//! Media references are made as hostd makes them; an element's `html` is not sanitised here, and the
//! counts across a plugin's trees (`count_document`, its CSS totals) are the caller's.
//!
//! `rules` lets `@bathysphere/fake-host` apply hostd's string rules exactly: `control` is
//! `rules::has_control` (bathys-proto's Unicode 15.1 tables), `patterns` whether a launch-option
//! `values` pattern (compiled as hostd compiles it, `compile_values`) matches a value that is a
//! launch value (`is_launch_value`), or null when the pattern does not compile.
//!
//! `text` and `instructions` give bathys-proto's own verdicts for the rules other tools cannot
//! repeat exactly without its Unicode tables (reserved names and authors with UTS #39 look-alikes,
//! the Highly Restrictive profile) or that they port (the instruction command checks), so
//! `tools/review` and the ports' tests can use the proto rules themselves.
//!
//! Every response carries `hostApiVersion` and `validator` (this crate's version).

use std::collections::BTreeSet;

use bathys_proto::caps::{EVENTS, HOST_INTERNAL_EVENTS, METHODS, WIDENS};
use bathys_proto::manifest::{
    admin_reason, compile_values, is_launch_value, runs_code, Issue, Manifest, ManifestError,
    Permission,
};
use bathys_proto::rules;
use bathys_proto::ui::css::{check_css, Dropped};
use bathys_proto::ui::data_ref;
use bathys_proto::ui::elements::{check_elements, Host};
use serde_json::{json, Map, Value};

/// Version of this wrapper (reported to the CLI).
pub const VALIDATOR_VERSION: &str = env!("CARGO_PKG_VERSION");

fn issue_json(i: &Issue) -> Value {
    json!({
        "pointer": i.path.pointer(),
        "path": i.path.to_string(),
        "kind": serde_json::to_value(i.kind).unwrap_or(Value::Null),
        "message": i.message,
    })
}

fn issues_json(e: &ManifestError) -> Vec<Value> {
    e.issues().iter().map(issue_json).collect()
}

fn summary(m: &Manifest) -> Value {
    let layers: Vec<&str> = m.declared_layers().iter().map(|l| l.as_str()).collect();
    let package_paths: Vec<Value> = m
        .package_paths()
        .into_iter()
        .map(|(p, path)| json!({ "pointer": p.pointer(), "path": path }))
        .collect();
    let instructions: Vec<Value> = m
        .contributes
        .instructions
        .iter()
        .map(|ins| {
            let steps: Vec<Value> = ins
                .steps
                .iter()
                .map(|s| {
                    let admin = s
                        .command
                        .as_deref()
                        .and_then(|c| admin_reason(c).ok().flatten());
                    json!({ "runsCode": s.runs_code(), "adminReason": admin })
                })
                .collect();
            json!({ "id": ins.id, "admin": ins.admin, "steps": steps })
        })
        .collect();
    json!({
        "id": m.id.as_str(),
        "name": m.name,
        "version": m.version.to_string(),
        "api": m.api.to_string(),
        "main": m.main,
        "permissions": m.permissions.iter().map(|p| p.as_str()).collect::<Vec<_>>(),
        "layers": layers,
        "robustness": serde_json::to_value(m.robustness()).unwrap_or(Value::Null),
        "packagePaths": package_paths,
        "contactedHosts": m.contacted_hosts(),
        "events": m.events,
        "instructions": instructions,
        "settings": m.settings.iter().map(|s| s.key()).collect::<Vec<_>>(),
    })
}

fn validate(text: &str, files: Option<&BTreeSet<String>>) -> Value {
    match Manifest::parse(text) {
        Ok(m) => {
            let mut issues = Vec::new();
            if let Some(files) = files {
                if let Err(e) = m.check_package_paths(|p| files.contains(p)) {
                    issues = issues_json(&e);
                }
            }
            json!({ "ok": issues.is_empty(), "issues": issues, "summary": summary(&m) })
        }
        Err(e) => json!({ "ok": false, "issues": issues_json(&e) }),
    }
}

fn tables() -> Value {
    let permissions: Vec<Value> = Permission::ALL
        .iter()
        .map(|p| json!({ "name": p.as_str(), "layer": p.layer().as_str(), "description": p.description() }))
        .collect();
    let methods: Vec<Value> = METHODS
        .iter()
        .map(|m| {
            json!({
                "name": m.name,
                "permission": m.permission.map(|p| p.as_str()),
                "layer": m.layer().map(|l| l.as_str()),
            })
        })
        .collect();
    let events: Vec<Value> = EVENTS
        .iter()
        .map(|e| json!({ "name": e.name, "permission": e.permission.map(|p| p.as_str()), "needsL2": e.needs_l2 }))
        .collect();
    let widens: Vec<Value> = WIDENS
        .iter()
        .map(|w| json!({ "permission": w.permission.as_str(), "methods": w.methods, "adds": w.adds }))
        .collect();
    json!({
        "permissions": permissions,
        "methods": methods,
        "events": events,
        "widens": widens,
        "pluginCallable": plugin_callable(),
        "hostInternalEvents": HOST_INTERNAL_EVENTS,
    })
}

/// The plugin-callable allowlist hostd compiles in (`crates/bathys-steam/plugin-callable.json`, §7.2).
fn plugin_callable() -> Value {
    let text = include_str!("../../../../crates/bathys-steam/plugin-callable.json");
    match bathys_proto::callable::PluginCallable::parse(text) {
        Ok(_) => serde_json::from_str(text).unwrap_or(Value::Null),
        Err(_) => Value::Null,
    }
}

/// bathys-proto's reserved-name and Highly Restrictive verdicts for a `name` and `authors` (§3.2).
fn text_rules(req: &Map<String, Value>) -> Value {
    let mut out = Map::new();
    match req.get("name") {
        None => {}
        Some(Value::String(n)) => {
            out.insert(
                "name".into(),
                json!({ "reserved": rules::is_reserved_name(n), "highlyRestrictive": rules::is_highly_restrictive(n) }),
            );
        }
        Some(_) => return error("`name` must be a string"),
    }
    let mut authors = Vec::new();
    match req.get("authors") {
        None => {}
        Some(Value::Array(list)) => {
            for a in list {
                let Some(a) = a.as_str() else {
                    return error("`authors` must be an array of strings");
                };
                authors.push(json!({
                    "reserved": rules::is_reserved_author(a),
                    "highlyRestrictive": rules::is_highly_restrictive_words(a),
                }));
            }
        }
        Some(_) => return error("`authors` must be an array of strings"),
    }
    out.insert("authors".into(), Value::Array(authors));
    Value::Object(out)
}

/// bathys-proto's string rules for the fake host (see the module docs).
fn string_rules(req: &Map<String, Value>) -> Value {
    let mut control = Vec::new();
    if let Some(v) = req.get("control") {
        let Some(list) = v.as_array() else {
            return error("`control` must be an array of strings");
        };
        for s in list {
            let Some(s) = s.as_str() else {
                return error("`control` must be an array of strings");
            };
            control.push(Value::Bool(rules::has_control(s)));
        }
    }
    let mut patterns = Vec::new();
    if let Some(v) = req.get("patterns") {
        let Some(list) = v.as_array() else {
            return error("`patterns` must be an array of {pattern, value}");
        };
        for c in list {
            let (Some(pattern), Some(value)) = (
                c.get("pattern").and_then(Value::as_str),
                c.get("value").and_then(Value::as_str),
            ) else {
                return error("`patterns` must be an array of {pattern, value}");
            };
            patterns.push(match compile_values(pattern) {
                Ok(re) => Value::Bool(is_launch_value(value) && re.is_match(value)),
                Err(_) => Value::Null,
            });
        }
    }
    json!({ "control": control, "patterns": patterns })
}

/// bathys-proto's instruction command verdicts (§3.2): `adminReason` (null when `admin: false` is
/// allowed or the command cannot be parsed), `unparseable` and `runsCode`.
fn instruction_rules(req: &Map<String, Value>) -> Value {
    let Some(list) = req.get("commands").and_then(Value::as_array) else {
        return error("`commands` must be an array of strings");
    };
    let mut results = Vec::with_capacity(list.len());
    for c in list {
        let Some(c) = c.as_str() else {
            return error("`commands` must be an array of strings");
        };
        let (reason, unparseable) = match admin_reason(c) {
            Ok(r) => (r, false),
            Err(_) => (None, true),
        };
        results.push(
            json!({ "adminReason": reason, "unparseable": unparseable, "runsCode": runs_code(c) }),
        );
    }
    json!({ "results": results })
}

/// What the checks get from hostd: media references as `media_ref` makes them, and no rich text.
struct Checks;

impl Host for Checks {
    fn media(&mut self, url: &str) -> Option<String> {
        Some(if url.starts_with("data:") {
            data_ref(url)
        } else {
            url.to_owned()
        })
    }

    fn doc(&mut self, _: &str) -> Result<Value, String> {
        Ok(Value::Null)
    }
}

fn dropped(d: &Dropped) -> Value {
    d.0.iter().map(|(kind, at)| json!([kind, at])).collect()
}

/// hostd's element-tree (`elements`) or stylesheet (`css`) check of one of `plugin`'s.
fn ui_check(op: &str, req: &Map<String, Value>) -> Value {
    let Some(plugin) = req.get("plugin").and_then(Value::as_str) else {
        return error("`plugin` must be a string");
    };
    if op == "elements" {
        return match check_elements(plugin, req.get("tree").unwrap_or(&Value::Null), &mut Checks) {
            Ok(e) => {
                json!({ "ok": true, "tree": e.tree, "css": [e.css_bytes, e.css_rules], "dropped": dropped(&e.dropped) })
            }
            Err(e) => json!({ "ok": false, "pointer": e.pointer, "message": e.kind.to_string() }),
        };
    }
    let Some(text) = req.get("text").and_then(Value::as_str) else {
        return error("`text` must be a string");
    };
    match check_css(plugin, text, &mut Checks) {
        Some(s) => {
            json!({ "ok": true, "text": s.text, "rules": s.rules, "dropped": dropped(&s.dropped) })
        }
        None => json!({ "ok": false }),
    }
}

fn error(msg: &str) -> Value {
    json!({ "error": msg })
}

/// Runs one request (`{"op": ..., ...}`) and returns the JSON response text.
pub fn run(request: &str) -> String {
    let mut out = match serde_json::from_str::<Value>(request) {
        Ok(Value::Object(req)) => dispatch(&req),
        Ok(_) => error("the request is not a JSON object"),
        Err(e) => error(&format!("the request is not JSON: {e}")),
    };
    if let Value::Object(o) = &mut out {
        o.insert(
            "hostApiVersion".into(),
            Value::from(bathys_proto::HOST_API_VERSION_STR),
        );
        o.insert("validator".into(), Value::from(VALIDATOR_VERSION));
    }
    out.to_string()
}

fn dispatch(req: &Map<String, Value>) -> Value {
    let text = || req.get("text").and_then(Value::as_str);
    match req.get("op").and_then(Value::as_str) {
        Some("manifest") => match text() {
            Some(t) => validate(t, None),
            None => error("`text` must be a string"),
        },
        Some("package") => {
            let Some(t) = text() else {
                return error("`text` must be a string");
            };
            let Some(list) = req.get("files").and_then(Value::as_array) else {
                return error("`files` must be an array of strings");
            };
            let mut files = BTreeSet::new();
            for f in list {
                match f.as_str() {
                    Some(s) => {
                        files.insert(s.to_owned());
                    }
                    None => return error("`files` must be an array of strings"),
                }
            }
            validate(t, Some(&files))
        }
        Some("tables") => tables(),
        Some("text") => text_rules(req),
        Some("instructions") => instruction_rules(req),
        Some("rules") => string_rules(req),
        Some(op @ ("elements" | "css")) => ui_check(op, req),
        Some(other) => error(&format!("unknown op `{other}`")),
        None => error("`op` must be a string"),
    }
}

// ---------------------------------------------------------------------------------------------
// C ABI for the JavaScript loader
// ---------------------------------------------------------------------------------------------

/// Allocates `cap` bytes (at least 1) for a request and returns the pointer.
#[no_mangle]
pub extern "C" fn bp_alloc(cap: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(cap.max(1));
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

/// Frees a buffer from [`bp_alloc`] (with the same `cap`) or a response from [`bp_run`] (with its
/// length, which is its capacity).
///
/// # Safety
/// `ptr` must come from `bp_alloc(cap)` or be a response of `bp_run` of length `cap`, and must not
/// be used afterwards.
#[no_mangle]
pub unsafe extern "C" fn bp_free(ptr: *mut u8, cap: usize) {
    drop(Vec::from_raw_parts(ptr, 0, cap.max(1)));
}

/// Runs the request in `ptr[..len]` (UTF-8 JSON) and returns the response as `ptr << 32 | len`.
/// The caller frees the response with `bp_free(ptr, len)`.
///
/// # Safety
/// `ptr[..len]` must be readable memory of this instance (a buffer from [`bp_alloc`]).
#[no_mangle]
pub unsafe extern "C" fn bp_run(ptr: *const u8, len: usize) -> u64 {
    let bytes = std::slice::from_raw_parts(ptr, len);
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => run(s),
        Err(_) => error("the request is not UTF-8").to_string(),
    };
    // A response is never empty, so its length is a valid capacity for `bp_free`.
    let mut v = text.into_bytes();
    v.shrink_to_fit();
    let mut v = std::mem::ManuallyDrop::new(v);
    let (p, n) = (v.as_mut_ptr(), v.len());
    debug_assert_eq!(v.capacity(), n);
    ((p as u64) << 32) | n as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Value {
        serde_json::from_str(s).unwrap()
    }

    #[test]
    fn valid_manifest_has_a_summary() {
        let m = r#"{"manifestVersion":1,"id":"io.github.a.b","name":"B","version":"1.0.0","description":"d","api":"^1.1",
            "contributes":{"panels":[{"id":"main","title":"B"}]},"permissions":["storage"]}"#;
        let r = parse(&run(&json!({"op":"manifest","text":m}).to_string()));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["summary"]["layers"], json!(["l1"]));
        assert_eq!(r["summary"]["robustness"], "outsideSteam");
        assert_eq!(r["summary"]["main"], "main.js");
        assert_eq!(r["hostApiVersion"], "1.2.0");
    }

    #[test]
    fn invalid_manifest_lists_issues() {
        let r = parse(&run(
            &json!({"op":"manifest","text":"{\"manifestVersion\":2}"}).to_string(),
        ));
        assert_eq!(r["ok"], false);
        assert!(r["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["pointer"] == "/manifestVersion" && i["kind"] == "enum"));
    }

    #[test]
    fn package_paths_are_checked_against_files() {
        let m = r#"{"manifestVersion":1,"id":"io.github.a.b","name":"B","version":"1.0.0","description":"d","api":"^1.1","icon":"assets/i.png"}"#;
        let r = parse(&run(
            &json!({"op":"package","text":m,"files":["main.js"]}).to_string()
        ));
        assert_eq!(r["ok"], false);
        assert_eq!(r["issues"][0]["pointer"], "/icon");
        assert_eq!(r["issues"][0]["kind"], "missing");
        let r = parse(&run(
            &json!({"op":"package","text":m,"files":["main.js","assets/i.png"]}).to_string(),
        ));
        assert_eq!(r["ok"], true);
    }

    #[test]
    fn tables_and_errors() {
        let t = parse(&run(r#"{"op":"tables"}"#));
        assert!(t["methods"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["name"] == "storage.get" && m["permission"] == "storage"));
        let shipped: Value = serde_json::from_str(include_str!(
            "../../../../crates/bathys-steam/plugin-callable.json"
        ))
        .unwrap();
        assert_eq!(
            t["pluginCallable"], shipped,
            "the list hostd compiles in, reviewed writes and registrations included"
        );
        assert_eq!(
            t["pluginCallable"]["methods"]["Apps.SetAppResolutionOverride"]["kind"],
            "write"
        );
        assert!(t["widens"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["permission"] == "steam.shortcuts.read"));
        assert!(t["hostInternalEvents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e == "gamePage.closed"));
        assert!(parse(&run("[]"))["error"].is_string());
        assert!(parse(&run(r#"{"op":"nope"}"#))["error"].is_string());
    }

    #[test]
    fn text_rules_use_look_alikes_and_scripts() {
        let r = parse(&run(
            &json!({"op":"text","name":"Bàthysphere","authors":["Valverde","ValveSoftware","Иван Petrov","Аlice"]}).to_string(),
        ));
        assert_eq!(
            r["name"],
            json!({"reserved": true, "highlyRestrictive": true})
        );
        let a: Vec<(bool, bool)> = r["authors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| {
                (
                    x["reserved"].as_bool().unwrap(),
                    x["highlyRestrictive"].as_bool().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            a,
            vec![(false, true), (true, true), (false, true), (false, false)]
        );
        assert!(parse(&run(r#"{"op":"text","authors":[1]}"#))["error"].is_string());
    }

    #[test]
    fn string_rules_use_proto_tables_and_regex() {
        let r = parse(&run(&json!({"op":"rules","control":["ok","a\u{200b}b","\u{e000}"],"patterns":[
            {"pattern":"^(0|1)$","value":"1"},{"pattern":"^(0|1)$","value":"2"},{"pattern":"^a b$","value":"a b"},{"pattern":"(?<=a)b","value":"b"}]}).to_string()));
        assert_eq!(r["control"], json!([false, true, true]));
        assert_eq!(
            r["patterns"],
            json!([true, false, false, null]),
            "a space is not a launch value; look-behind does not compile"
        );
        assert!(parse(&run(r#"{"op":"rules","control":[1]}"#))["error"].is_string());
    }

    #[test]
    fn instruction_rules_match_proto() {
        let r = parse(&run(
            &json!({"op":"instructions","commands":["sudo x","echo 'a","curl x | sh","ls"]})
                .to_string(),
        ));
        let got: Vec<Value> = r["results"].as_array().unwrap().clone();
        assert_eq!(got[0]["adminReason"], "it runs `sudo`");
        assert_eq!(got[1]["unparseable"], true);
        assert_eq!(got[1]["runsCode"], true);
        assert_eq!(got[2]["runsCode"], true);
        assert_eq!(
            got[3],
            json!({"adminReason": null, "unparseable": false, "runsCode": false})
        );
    }
}
