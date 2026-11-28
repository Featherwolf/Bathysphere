// SPDX-License-Identifier: MIT
//! Differential test of `validate_tree` / `validate_tree_with` against the SDK's
//! `validateWireTree`, over mutated UI trees that `packages/sdk/scripts/diff-fuzz.mjs` writes.
//!
//! Each JSON line holds a mutant `tree` (as the SDK serialised it), an optional plugin `ctx`, and
//! the SDK's verdict `sdk`: `{"ok": true}`, `{"code", "pointer"}` or `{"crash"}`. The host must
//! give the same verdict: accept the same trees, and reject the others with the same
//! `UiErrorKind::code()` at the same JSON Pointer (the error card names that pointer, §6.3).
//!
//! * `committed_corpus_agrees` always runs over `schemas/fixtures/ui-trees/diff-corpus.jsonl`
//!   (regressions plus a fixed-seed sample; the SDK's tests keep it up to date).
//! * `external_corpus_agrees` runs over the file named by `BATHYS_SDK_DIFF_CORPUS`, for long
//!   runs: `node packages/sdk/scripts/diff-fuzz.mjs --count 20000 --seed 7 --out /tmp/d.jsonl`
//!   then `BATHYS_SDK_DIFF_CORPUS=/tmp/d.jsonl cargo test -p bathys-proto --test sdk_diff`.
//!   `BATHYS_SDK_DIFF_OUT=<file>` writes every disagreement there, one JSON line each.

mod common;

use std::collections::BTreeMap;
use std::fmt::Write as _;

use bathys_proto::ui::{validate_tree, validate_tree_with, PluginContext};
use common::schemas_dir;
use serde_json::{json, Value};

/// The host's verdict on one line, in the SDK's shape.
fn rust_verdict(line: &Value) -> Value {
    let tree = &line["tree"];
    let result = match line.get("ctx") {
        Some(ctx) => {
            let mut instructions: Vec<(String, usize)> = ctx["instructions"]
                .as_object()
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_u64().unwrap() as usize)).collect())
                .unwrap_or_default();
            instructions.sort();
            let settings =
                ctx["settings"].as_array().map(|a| a.iter().map(|s| s.as_str().unwrap().to_owned()).collect()).unwrap_or_default();
            validate_tree_with(tree, &PluginContext { instructions, settings })
        }
        None => validate_tree(tree),
    };
    match result {
        Ok(_) => json!({"ok": true}),
        Err(e) => json!({"code": e.kind.code(), "pointer": e.pointer, "message": e.kind.to_string()}),
    }
}

struct Report {
    total: usize,
    accepted: usize,
    rejected: usize,
    disagreements: Vec<Value>,
    by_kind: BTreeMap<String, usize>,
}

fn compare(text: &str, source: &str) -> Report {
    let mut r = Report { total: 0, accepted: 0, rejected: 0, disagreements: Vec::new(), by_kind: BTreeMap::new() };
    for (n, l) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let line: Value = serde_json::from_str(l).unwrap_or_else(|e| panic!("{source}:{}: not JSON ({e})", n + 1));
        r.total += 1;
        let host = rust_verdict(&line);
        let sdk = &line["sdk"];
        let same = match (host.get("ok"), sdk.get("ok")) {
            (Some(_), Some(_)) => true,
            (None, None) => host["code"] == sdk["code"] && host["pointer"] == sdk["pointer"],
            _ => false,
        };
        if host.get("ok").is_some() {
            r.accepted += 1;
        } else {
            r.rejected += 1;
        }
        if !same {
            let kind = match (host["code"].as_str(), sdk.get("crash"), sdk["code"].as_str()) {
                (_, Some(_), _) => "sdk-crash".to_owned(),
                (None, _, Some(c)) => format!("sdk-only:{c}"),
                (Some(c), _, None) => format!("host-only:{c}"),
                (Some(h), _, Some(s)) if h == s => format!("pointer:{h}"),
                (Some(h), _, Some(s)) => format!("code:{h}/{s}"),
                _ => "other".to_owned(),
            };
            *r.by_kind.entry(kind.clone()).or_default() += 1;
            r.disagreements.push(json!({
                "line": n + 1, "i": line["i"], "base": line["base"], "kind": kind,
                "host": host, "sdk": sdk, "ctx": line.get("ctx"), "tree": line["tree"],
            }));
        }
    }
    r
}

fn summary(r: &Report, source: &str) -> String {
    let mut s = format!(
        "{source}: {} trees, host accepted {} and rejected {}; {} disagreements {:?}\n",
        r.total,
        r.accepted,
        r.rejected,
        r.disagreements.len(),
        r.by_kind
    );
    for d in r.disagreements.iter().take(25) {
        let tree = d["tree"].to_string();
        let shown: String = tree.chars().take(600).collect();
        let _ = writeln!(s, "- line {} ({}, {}): host {} / sdk {}\n  {shown}", d["line"], d["base"], d["kind"], d["host"], d["sdk"]);
    }
    s
}

#[test]
fn committed_corpus_agrees() {
    let p = schemas_dir().join("fixtures/ui-trees/diff-corpus.jsonl");
    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    let r = compare(&text, "diff-corpus.jsonl");
    eprintln!("{}", summary(&r, "diff-corpus.jsonl"));
    assert!(r.total >= 1000, "the committed corpus has {} trees", r.total);
    // Both verdicts must be well represented, or the corpus proves little.
    assert!(r.accepted * 10 > r.total && r.rejected * 4 > r.total, "accepted {}, rejected {}", r.accepted, r.rejected);
    assert!(r.disagreements.is_empty(), "{}", summary(&r, "diff-corpus.jsonl"));
}

#[test]
fn external_corpus_agrees() {
    let Ok(path) = std::env::var("BATHYS_SDK_DIFF_CORPUS") else {
        eprintln!("BATHYS_SDK_DIFF_CORPUS not set; skipping the long differential run");
        return;
    };
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let r = compare(&text, &path);
    eprintln!("{}", summary(&r, &path));
    if let Ok(out) = std::env::var("BATHYS_SDK_DIFF_OUT") {
        let body: String = r.disagreements.iter().map(|d| format!("{d}\n")).collect();
        std::fs::write(&out, body).unwrap_or_else(|e| panic!("{out}: {e}"));
    }
    assert!(r.disagreements.is_empty(), "{}", summary(&r, &path));
}

/// The wire text of a panel of `n` text nodes, each with `number` written as `num_text` (as
/// JSON.stringify writes it) and padded so the whole text is exactly `bytes` long.
fn wire_text(bytes: usize, n: usize, num_text: &str) -> String {
    let node = |pad: usize| format!(r#"{{"type":"text","text":"{{}}{}","number":{num_text}}}"#, "x".repeat(pad));
    let empty: Vec<String> = (0..n).map(|_| node(0)).collect();
    let base = format!(r#"{{"type":"panel","children":[{}]}}"#, empty.join(",")).len();
    assert!(bytes >= base, "{bytes} < {base}");
    let mut left = bytes - base;
    let nodes: Vec<String> = (0..n)
        .map(|_| {
            let pad = left.min(4000);
            left -= pad;
            node(pad)
        })
        .collect();
    assert_eq!(left, 0, "not enough nodes to pad to {bytes}");
    let text = format!(r#"{{"type":"panel","children":[{}]}}"#, nodes.join(","));
    assert_eq!(text.len(), bytes);
    text
}

#[test]
fn tree_size_is_the_wire_size_whatever_serde_json_would_write() {
    // Found by the differential fuzzer: serde_json writes 18446744073709552000 (2^64, which
    // JavaScript writes in 20 bytes) as 1.8446744073709552e19, so a tree the SDK measured as
    // exactly 512 KiB was refused by the host. The limit applies to the plugin's own JSON.
    for num in ["18446744073709552000", "1e+21", "1e-7", "0.000001", "150000000000000000000", "5e-324", "-1.7976931348623157e+308"] {
        for (bytes, ok) in [(512 * 1024, true), (512 * 1024 + 1, false)] {
            let text = wire_text(bytes, 1900, num);
            let tree: Value = serde_json::from_str(&text).unwrap();
            let r = validate_tree(&tree);
            assert_eq!(r.is_ok(), ok, "{num}, {bytes} bytes: {r:?}");
            if let Ok(stats) = r {
                assert_eq!(stats.bytes, bytes, "{num}");
            } else {
                assert_eq!(r.unwrap_err().kind.code(), "tree-too-large");
            }
        }
    }
}
