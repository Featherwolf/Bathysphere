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
//! | `tables` | `{}` | `{hostApiVersion, permissions, methods, events}` |
//!
//! Every response carries `hostApiVersion` and `validator` (this crate's version).

use std::collections::BTreeSet;

use bathys_proto::caps::{EVENTS, METHODS};
use bathys_proto::manifest::{admin_reason, Issue, Manifest, ManifestError, Permission};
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
    json!({ "permissions": permissions, "methods": methods, "events": events })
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
        assert_eq!(r["hostApiVersion"], "1.1.0");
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
        assert!(parse(&run("[]"))["error"].is_string());
        assert!(parse(&run(r#"{"op":"nope"}"#))["error"].is_string());
    }
}
