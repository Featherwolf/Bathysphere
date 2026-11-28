// SPDX-License-Identifier: GPL-2.0-or-later
//! Checks the fake hostd's transcripts (JSON lines `{kind, op, v}` written by the browser tests)
//! with bathys-proto itself, so the fake speaks hostd's real shapes:
//! - `request`: the params the web UI sent, `api::normalize_params(op, v)`;
//! - `result`: what the fake answered, `api::normalize_result(op, v)`;
//! - `push`: a push envelope, `api::Push` then `api::check_push`;
//! - `tree`: a delivered tree, `ui::validate_delivered(v, false)`.
//! Built by scripts/proto-check.mjs with rustc against the workspace's compiled bathys-proto.
use std::io::BufRead;

use bathys_proto::api::{self, Push};
use serde_json::Value;

fn main() {
    let mut checked = 0u64;
    let mut failures = 0u64;
    let mut kinds = std::collections::BTreeMap::<String, u64>::new();
    for path in std::env::args().skip(1) {
        let file = std::fs::File::open(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        for (i, line) in std::io::BufReader::new(file).lines().enumerate() {
            let line = line.unwrap_or_else(|e| panic!("{path}: {e}"));
            if line.trim().is_empty() {
                continue;
            }
            let v: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{path}:{}: {e}", i + 1));
            let kind = v["kind"].as_str().unwrap_or("").to_owned();
            let op = v["op"].as_str().unwrap_or("").to_owned();
            let body = &v["v"];
            let r: Result<(), String> = match kind.as_str() {
                "request" => api::normalize_params(&op, body).map(|_| ()).map_err(|e| e.message.clone()),
                "result" => api::normalize_result(&op, body).map(|_| ()).map_err(|e| e.message.clone()),
                "push" => serde_json::from_value::<Push>(body.clone()).map_err(|e| e.to_string()).and_then(|p| api::check_push(&p)),
                "tree" => bathys_proto::ui::validate_delivered(body, false).map(|_| ()).map_err(|e| format!("{e:?}")),
                other => Err(format!("unknown kind {other}")),
            };
            checked += 1;
            *kinds.entry(format!("{kind} {op}")).or_default() += 1;
            if let Err(e) = r {
                failures += 1;
                eprintln!("{path}:{}: {kind} {op}: {e}", i + 1);
            }
        }
    }
    let ops: Vec<String> = kinds.keys().cloned().collect();
    println!("{}", serde_json::json!({ "checked": checked, "failures": failures, "kinds": ops }));
    std::process::exit(if failures == 0 { 0 } else { 1 });
}
