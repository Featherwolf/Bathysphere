// SPDX-License-Identifier: MIT
//! Deterministic fuzzing and differential tests (no extra dependencies).
//!
//! Inputs are the shared fixtures, mutated by a seeded PRNG (xorshift64*): values are replaced by
//! ones on or next to rule boundaries, keys are added, removed and renamed, arrays are shrunk,
//! grown and reordered, strings are cut and extended. For every mutant:
//!
//! * nothing panics;
//! * `validate_tree` and `Node::from_value` agree, and a typed tree's JSON form re-validates to
//!   the same typed tree;
//! * the JSON Schema gives the same verdict as the Rust validator, except where the Rust error is
//!   one of the documented Rust-only rules (`schemaSkip` reasons);
//! * a manifest that parses re-parses identically from its canonical form;
//! * the line codec agrees with a trivially correct reference splitter under random chunking;
//! * protocol lines and broker params that decode re-encode to something that decodes the same.
//!
//! `BATHYS_FUZZ_SEED=<u64>` and `BATHYS_FUZZ_ITERS=<n>` (per target) override the defaults, for
//! longer local runs; a failure message includes the seed and the mutant.

mod common;

use std::io::{BufReader, Cursor};

use bathys_proto::manifest::{Issue, IssueKind, Manifest};
use bathys_proto::rpc::codec::{decode_line, encode_line, CodecError, LineReader, LineSplitter};
use bathys_proto::rpc::{broker, HostToRuntime, RuntimeToHost};
use bathys_proto::ui::{validate_tree, Node, UiError, UiErrorKind, MAX_HANDLER_DIGITS, MAX_IMAGE_DATA_BYTES, MAX_STRING_BYTES};
use common::*;
use serde_json::{json, Map, Value};

// ---------------------------------------------------------------------------------------------
// PRNG and mutation engine
// ---------------------------------------------------------------------------------------------

/// xorshift64*: small, fast, deterministic.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

fn env_u64(name: &str) -> Option<u64> {
    std::env::var(name).ok().and_then(|s| s.parse().ok())
}

fn seed(target: u64) -> u64 {
    env_u64("BATHYS_FUZZ_SEED").unwrap_or(0x0ba7_4a5f_e2e5_eed0) ^ target.wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

fn iters(default: usize) -> usize {
    env_u64("BATHYS_FUZZ_ITERS").map_or(default, |n| n as usize)
}

/// Strings and keys a mutation draws from, on top of generic boundary values.
struct Dict {
    strings: &'static [&'static str],
    keys: &'static [&'static str],
}

fn random_text(rng: &mut Rng) -> String {
    const POOL: &[char] = &[
        'a', 'Z', '0', '9', '-', '_', '.', '/', '\\', ':', ' ', '\n', '\t', '\u{0}', '\u{7f}', 'é', '€', '😀', '\u{2028}', '*', '@', '?',
        '#', '%', '"', '~',
    ];
    let n = rng.below(12);
    (0..n).map(|_| *rng.pick(POOL)).collect()
}

fn boundary_number(rng: &mut Rng) -> Value {
    match rng.below(4) {
        0 => json!(*rng.pick(&[0i64, 1, -1, 2, 3, 4, 5, 8, 9, 16, 17, 31, 32, 33, 48, 49, 64, 65, 100, 101, 255, 256, 65535])),
        1 => json!(*rng.pick(&[0.5f64, -0.5, 1.5, 2.0, 0.1, 1e-300, 1e308, -1e308, 4.000_000_1, 0.999_999])),
        2 => json!(u64::MAX),
        _ => json!(i64::MIN),
    }
}

fn interesting(rng: &mut Rng, dict: &Dict) -> Value {
    match rng.below(13) {
        0 => Value::Null,
        1 => Value::Bool(rng.chance(50)),
        2 | 3 => boundary_number(rng),
        4..=6 => Value::String((*rng.pick(dict.strings)).to_owned()),
        7 => Value::String("a".repeat(*rng.pick(&[0usize, 1, 63, 64, 65, 300, 301, 4095, 4096, 4097]))),
        8 => Value::String("é".repeat(*rng.pick(&[32usize, 33, 2048, 2049]))),
        9 => Value::String(random_text(rng)),
        10 => json!([]),
        11 => json!({}),
        _ => Value::Array(vec![Value::String((*rng.pick(dict.strings)).to_owned())]),
    }
}

/// Apply one mutation somewhere in `v`.
fn mutate(v: &mut Value, rng: &mut Rng, dict: &Dict) {
    if rng.chance(70) {
        match v {
            Value::Object(m) if !m.is_empty() => {
                let k = m.keys().nth(rng.below(m.len())).cloned().unwrap();
                return mutate(m.get_mut(&k).unwrap(), rng, dict);
            }
            Value::Array(a) if !a.is_empty() => {
                let i = rng.below(a.len());
                return mutate(&mut a[i], rng, dict);
            }
            _ => {}
        }
    }
    apply(v, rng, dict);
}

fn apply(v: &mut Value, rng: &mut Rng, dict: &Dict) {
    match v {
        Value::Object(m) => match rng.below(5) {
            0 if !m.is_empty() => {
                let k = m.keys().nth(rng.below(m.len())).cloned().unwrap();
                m.remove(&k);
            }
            1 if !m.is_empty() => {
                // Rename a key, keeping its value.
                let k = m.keys().nth(rng.below(m.len())).cloned().unwrap();
                let val = m.remove(&k).unwrap();
                m.insert((*rng.pick(dict.keys)).to_owned(), val);
            }
            2 => *v = interesting(rng, dict),
            _ => {
                let k = if rng.chance(85) { (*rng.pick(dict.keys)).to_owned() } else { random_text(rng) };
                m.insert(k, interesting(rng, dict));
            }
        },
        Value::Array(a) => match rng.below(6) {
            0 if !a.is_empty() => {
                a.remove(rng.below(a.len()));
            }
            1 if !a.is_empty() => {
                let i = rng.below(a.len());
                let dup = a[i].clone();
                a.insert(rng.below(a.len() + 1), dup);
            }
            2 if a.len() > 1 => {
                let (i, j) = (rng.below(a.len()), rng.below(a.len()));
                a.swap(i, j);
            }
            3 => *v = interesting(rng, dict),
            _ => a.insert(rng.below(a.len() + 1), interesting(rng, dict)),
        },
        Value::String(s) => match rng.below(4) {
            0 if !s.is_empty() => {
                let cut = s.char_indices().map(|(i, _)| i).nth(rng.below(s.chars().count())).unwrap_or(0);
                s.truncate(cut);
            }
            1 => s.push_str(&random_text(rng)),
            2 => *s = (*rng.pick(dict.strings)).to_owned(),
            _ => *v = interesting(rng, dict),
        },
        _ => *v = interesting(rng, dict),
    }
}

fn mutant(base: &Value, rng: &mut Rng, dict: &Dict) -> Value {
    let mut v = base.clone();
    for _ in 0..1 + rng.below(3) {
        mutate(&mut v, rng, dict);
    }
    v
}

/// Small fixtures only: mutating the 2000-node ones would be slow and adds nothing.
fn small(fixtures: Vec<Fixture>) -> Vec<Value> {
    fixtures.into_iter().filter(|f| f.text.len() < 16 * 1024).map(|f| f.value).collect()
}

// ---------------------------------------------------------------------------------------------
// UI trees
// ---------------------------------------------------------------------------------------------

const UI_DICT: Dict = Dict {
    strings: &[
        "panel",
        "section",
        "row",
        "column",
        "text",
        "image",
        "divider",
        "spacer",
        "progress",
        "badge",
        "button",
        "toggle",
        "slider",
        "select",
        "textField",
        "list",
        "listItem",
        "tabs",
        "start",
        "center",
        "end",
        "body",
        "caption",
        "heading",
        "mono",
        "muted",
        "neutral",
        "good",
        "warn",
        "bad",
        "primary",
        "secondary",
        "danger",
        "h:0",
        "h:1",
        "h:01",
        "h:1.5",
        "h:-1",
        "h:9007199254740991",
        "h:9007199254740992",
        "h:10000000000000000",
        "asset:assets/a.png",
        "asset:a.webp",
        "asset:assets/a.gif",
        "asset:../a.png",
        "asset:/a.png",
        "asset:",
        "asset:.a.png",
        "data:image/png;base64,iVBORw0KGgo=",
        "data:image/png;base64,",
        "data:image/png;base64,AAA",
        "data:image/jpeg;base64,AA==",
        "data:image/gif;base64,AAAA",
        "data:image/svg+xml;base64,AAAA",
        "data:image/webp;base64,A===",
        "https://example.com/a.png",
        "",
    ],
    keys: &[
        "type",
        "key",
        "children",
        "title",
        "gap",
        "align",
        "text",
        "variant",
        "wrap",
        "src",
        "alt",
        "width",
        "height",
        "value",
        "label",
        "tone",
        "icon",
        "disabled",
        "onClick",
        "description",
        "onChange",
        "min",
        "max",
        "step",
        "valueLabel",
        "notches",
        "options",
        "placeholder",
        "onSubmit",
        "secret",
        "trailing",
        "tabs",
        "id",
        "onclick",
    ],
};

/// Is `e` one of the rules `ui-tree.schema.json` cannot express (its `description` lists them)?
fn ui_rust_only(e: &UiError, tree: &Value) -> bool {
    match &e.kind {
        UiErrorKind::TooManyNodes | UiErrorKind::TooDeep | UiErrorKind::TooManyHandlers | UiErrorKind::TreeTooLarge { .. } => true,
        // The schema's maxLength counts characters; the host counts UTF-8 bytes.
        UiErrorKind::StringTooLong { max, .. } => {
            tree.pointer(&e.pointer).and_then(Value::as_str).is_some_and(|s| s.chars().count() <= *max)
        }
        // Prop values the schema types only loosely (§6.2 shapes, §6.4 sources, ranges, options),
        // and rules across nodes.
        UiErrorKind::InvalidProp { .. }
        | UiErrorKind::DuplicateKey(_)
        | UiErrorKind::UnknownReference { .. }
        | UiErrorKind::FocusableInCard
        | UiErrorKind::InvalidChild { .. }
        | UiErrorKind::TooManyRemoteImages => true,
        // 16 digits that the pattern allows but that exceed 2^53 - 1.
        UiErrorKind::InvalidHandler(h) => h.strip_prefix("h:").is_some_and(|d| {
            !d.is_empty() && d.len() <= MAX_HANDLER_DIGITS && d.bytes().all(|b| b.is_ascii_digit()) && !d.starts_with('0')
        }),
        _ => false,
    }
}

#[test]
fn ui_trees_fuzz_rust_node_and_schema_agree() {
    let reg = registry();
    let schema = validator(&reg, "ui-tree.schema.json");
    let mut bases = small(fixtures("ui-trees", "valid"));
    bases.extend(small(fixtures("ui-trees", "invalid")));
    let mut rng = Rng::new(seed(1));
    let (mut accepted, mut rejected, mut rust_only) = (0usize, 0usize, 0usize);
    for i in 0..iters(6000) {
        let base = &bases[i % bases.len()];
        let v = mutant(base, &mut rng, &UI_DICT);
        let rust = validate_tree(&v);
        let node = Node::from_value(&v);
        assert_eq!(rust.is_ok(), node.is_ok(), "validate_tree and Node::from_value disagree on {v}");
        if let Ok(n) = &node {
            let back = n.to_value();
            validate_tree(&back).unwrap_or_else(|e| panic!("to_value() of a valid tree is invalid ({e}): {back}"));
            assert_eq!(&Node::from_value(&back).unwrap(), n, "to_value round trip changed {v}");
            // Every handler the typed tree reports is in the JSON tree.
            let mut ids = Vec::new();
            n.walk(&mut |_, node| ids.extend(node.handlers()));
            assert_eq!(ids.len(), bathys_proto::ui::handler_ids(&v).len(), "{v}");
        }
        let schema_ok = schema.is_valid(&v);
        match &rust {
            Ok(_) => {
                accepted += 1;
                assert!(schema_ok, "schema rejects a tree bathys-proto accepts: {}\n{v}", schema_errors(&schema, &v));
            }
            Err(e) => {
                rejected += 1;
                // The host draws an error card instead; it must itself be a valid tree.
                validate_tree(&bathys_proto::ui::error_card("Plugin", e)).unwrap_or_else(|x| panic!("error card for {e} is invalid: {x}"));
                if schema_ok {
                    assert!(ui_rust_only(e, &v), "schema accepts a tree bathys-proto rejects ({e}):\n{v}");
                    rust_only += 1;
                }
            }
        }
    }
    // The mutator must exercise both verdicts, or the test proves nothing.
    assert!(accepted * 40 > iters(6000) && rejected * 4 > iters(6000), "accepted {accepted}, rejected {rejected}");
    eprintln!("ui fuzz: {accepted} accepted, {rejected} rejected ({rust_only} by Rust-only rules)");
}

#[test]
fn ui_limits_are_exact() {
    // Strings: 4096 bytes pass, 4097 fail, whatever the character width.
    for (s, ok) in [
        ("a".repeat(MAX_STRING_BYTES), true),
        ("a".repeat(MAX_STRING_BYTES + 1), false),
        ("é".repeat(2048), true),
        (format!("{}a", "é".repeat(2048)), false),
    ] {
        let t = json!({"type": "panel", "children": [{"type": "text", "text": s}]});
        assert_eq!(validate_tree(&t).is_ok(), ok, "{} bytes", s.len());
    }
    // Image data URLs: the whole URL counts, 256 KiB pass.
    let prefix = "data:image/png;base64,";
    let fill = |n: usize| format!("{prefix}{}", "A".repeat(n));
    let at_limit = fill(((MAX_IMAGE_DATA_BYTES - prefix.len()) / 4) * 4);
    assert!(at_limit.len() <= MAX_IMAGE_DATA_BYTES);
    let over = fill(((MAX_IMAGE_DATA_BYTES - prefix.len()) / 4 + 1) * 4);
    assert!(over.len() > MAX_IMAGE_DATA_BYTES);
    let img = |src: &str| json!({"type": "panel", "children": [{"type": "image", "src": src, "alt": ""}]});
    assert!(validate_tree(&img(&at_limit)).is_ok());
    assert_eq!(validate_tree(&img(&over)).unwrap_err().kind.code(), "string-too-long");
    // An asset path is a normal string (4 KB), and a package path (≤ 256 characters).
    let long_asset = format!("asset:{}.png", "a".repeat(252));
    assert!(validate_tree(&img(&long_asset)).is_ok(), "256-character path");
    let too_long_asset = format!("asset:{}.png", "a".repeat(253));
    assert_eq!(validate_tree(&img(&too_long_asset)).unwrap_err().kind.code(), "invalid-prop");
}

// ---------------------------------------------------------------------------------------------
// Manifests
// ---------------------------------------------------------------------------------------------

const MANIFEST_DICT: Dict = Dict {
    strings: &[
        "io.github.alice.notes",
        "a.b.c",
        "a.b",
        "A.b.c",
        "1.0.0",
        "1.0.0-beta.1",
        "1.0",
        "01.0.0",
        "^1.0",
        ">=1.0.0, <2.0.0",
        "^2.0",
        "*",
        "main.js",
        "main.mjs",
        "../main.js",
        "/main.js",
        "assets/icon.png",
        "assets/a.gif",
        "assets/t.json",
        "assets/w.cube",
        "storage",
        "network",
        "secrets",
        "steam.shim",
        "files.plugin",
        "display.looks",
        "nope",
        "sandboxed",
        "privileged",
        "api.example.com",
        "localhost",
        "a.local",
        "1.2.3.4",
        "*.example.com",
        "Example.com",
        "https://github.com/alice/x",
        "http://github.com/alice/x",
        "MIT",
        "GPL-2.0-or-later",
        "toggle",
        "slider",
        "select",
        "text",
        "main",
        "Main",
        "-a",
        "utilities",
        "a",
        "",
    ],
    keys: &[
        "manifestVersion",
        "id",
        "name",
        "version",
        "description",
        "authors",
        "license",
        "source",
        "api",
        "main",
        "icon",
        "categories",
        "contributes",
        "permissions",
        "network",
        "settings",
        "tier",
        "$schema",
        "panels",
        "gamePageSections",
        "quickAccessTabs",
        "libraryContextMenu",
        "commands",
        "background",
        "themes",
        "looks",
        "title",
        "label",
        "tokens",
        "lut",
        "key",
        "type",
        "default",
        "min",
        "max",
        "step",
        "options",
        "value",
        "bogus",
    ],
};

/// Is `issue` one of the rules `manifest.schema.json` cannot express (its `description`)?
fn manifest_rust_only(issue: &Issue) -> bool {
    let p = issue.path.pointer();
    match issue.kind {
        IssueKind::Incompatible | IssueKind::Forbidden => true,
        // Uniqueness by a member of objects (ids, keys, hosts, names, values).
        IssueKind::Duplicate => true,
        // References and permission rules across fields (`when`, event permissions, scoped
        // permissions that require their fields, media hosts that need `network`).
        IssueKind::Dependency => true,
        // network + distinct media hosts ≤ 16.
        IssueKind::TooMany => p == "/media",
        // A `values` regex that does not compile under the size limit.
        IssueKind::Pattern if p.starts_with("/launchOptions/vars/") && p.ends_with("/values") => true,
        // Slider min < max, default within range; select default among the options.
        IssueKind::Range | IssueKind::Enum => p.starts_with("/settings/") && (p.ends_with("/default") || p.ends_with("/max")),
        // The schema only approximates the semver crate's range grammar.
        IssueKind::Semver => p == "/api",
        // Whole-manifest size.
        IssueKind::Length => p.is_empty(),
        _ => false,
    }
}

#[test]
fn manifests_fuzz_rust_and_schema_agree() {
    let reg = registry();
    let schema = validator(&reg, "manifest.schema.json");
    let mut bases = small(fixtures("manifests", "valid"));
    bases.extend(small(fixtures("manifests", "invalid")));
    let mut rng = Rng::new(seed(2));
    let (mut accepted, mut rejected) = (0usize, 0usize);
    for i in 0..iters(4000) {
        let v = mutant(&bases[i % bases.len()], &mut rng, &MANIFEST_DICT);
        let text = serde_json::to_string(&v).unwrap();
        let rust = Manifest::parse(&text);
        assert_eq!(rust.is_ok(), Manifest::from_value(&v).is_ok(), "parse and from_value disagree on {v}");
        if let Ok(m) = &rust {
            let canonical = serde_json::to_string(m).unwrap();
            assert_eq!(&Manifest::parse(&canonical).unwrap_or_else(|e| panic!("canonical form invalid ({e}): {canonical}")), m);
            assert!(m.validate().is_ok());
            let _ = (m.declared_layers(), m.robustness(), m.default_settings(), m.surfaces(), m.package_paths());
        }
        let schema_ok = schema.is_valid(&v);
        match &rust {
            Ok(_) => {
                accepted += 1;
                assert!(schema_ok, "schema rejects a manifest bathys-proto accepts: {}\n{v}", schema_errors(&schema, &v));
            }
            Err(e) => {
                rejected += 1;
                assert!(!e.issues.is_empty());
                if schema_ok {
                    assert!(e.issues.iter().all(manifest_rust_only), "schema accepts a manifest bathys-proto rejects ({e}):\n{v}");
                }
            }
        }
    }
    assert!(accepted * 80 > iters(4000) && rejected * 4 > iters(4000), "accepted {accepted}, rejected {rejected}");
}

// ---------------------------------------------------------------------------------------------
// Line codec
// ---------------------------------------------------------------------------------------------

/// The reference splitter: split on `\n`; a line longer than `max` is an error; a non-empty
/// unterminated tail is a line.
fn reference_lines(stream: &[u8], max: usize) -> Vec<Result<Vec<u8>, ()>> {
    let mut parts: Vec<&[u8]> = stream.split(|&b| b == b'\n').collect();
    let tail = parts.pop().unwrap_or_default();
    let mut out: Vec<Result<Vec<u8>, ()>> = parts.into_iter().map(|l| if l.len() > max { Err(()) } else { Ok(l.to_vec()) }).collect();
    if !tail.is_empty() {
        out.push(if tail.len() > max { Err(()) } else { Ok(tail.to_vec()) });
    }
    out
}

fn simplify(r: Result<Vec<u8>, CodecError>) -> Result<Vec<u8>, ()> {
    match r {
        Ok(l) => Ok(l),
        Err(CodecError::LineTooLong { .. }) => Err(()),
        Err(e) => panic!("unexpected codec error {e}"),
    }
}

#[test]
fn line_codec_matches_reference_under_random_chunking() {
    let mut rng = Rng::new(seed(3));
    for _ in 0..iters(3000) {
        let max = 1 + rng.below(40);
        let mut stream = Vec::new();
        for _ in 0..rng.below(12) {
            // Lines around the limit, short ones, empty ones.
            let len = match rng.below(4) {
                0 => max,
                1 => max + 1,
                2 => rng.below(3 * max),
                _ => 0,
            };
            stream.extend((0..len).map(|_| *rng.pick(b"ab{}\":\r ")));
            if rng.chance(90) {
                stream.push(b'\n');
            }
        }
        let expected = reference_lines(&stream, max);

        let mut splitter = LineSplitter::with_limit(max);
        let mut got = Vec::new();
        let mut rest = &stream[..];
        while !rest.is_empty() {
            let n = 1 + rng.below(rest.len().min(2 * max + 2));
            splitter.push(&rest[..n]);
            rest = &rest[n..];
            if rng.chance(70) {
                while let Some(l) = splitter.next_line() {
                    got.push(simplify(l));
                }
            }
        }
        while let Some(l) = splitter.finish() {
            got.push(simplify(l));
        }
        assert_eq!(got, expected, "LineSplitter, max {max}, stream {:?}", String::from_utf8_lossy(&stream));

        let cap = 1 + rng.below(2 * max + 2);
        let mut reader = LineReader::with_limit(BufReader::with_capacity(cap, Cursor::new(stream.clone())), max);
        let mut got = Vec::new();
        loop {
            match reader.read_line() {
                Ok(Some(l)) => got.push(Ok(l)),
                Ok(None) => break,
                Err(e) => got.push(simplify(Err(e))),
            }
        }
        assert_eq!(got, expected, "LineReader, max {max}, capacity {cap}, stream {:?}", String::from_utf8_lossy(&stream));
    }
}

/// Byte-level damage: flip, insert, delete, truncate.
fn damage(line: &[u8], rng: &mut Rng) -> Vec<u8> {
    let mut b = line.to_vec();
    for _ in 0..1 + rng.below(3) {
        match rng.below(4) {
            0 if !b.is_empty() => {
                let i = rng.below(b.len());
                b[i] = *rng.pick(b"{}[]\":,0-9eE.\\nutfaxy\x00\xff\xc3 ");
            }
            1 => {
                let i = rng.below(b.len() + 1);
                b.insert(i, *rng.pick(b"{}[]\":,1.e\\\xc3\xa9"));
            }
            2 if !b.is_empty() => {
                b.remove(rng.below(b.len()));
            }
            _ => b.truncate(rng.below(b.len() + 1)),
        }
    }
    b
}

#[test]
fn protocol_lines_fuzz_decode_without_panics_and_round_trip() {
    let host: Vec<Vec<u8>> = [
        json!({"t": "init", "manifest": serde_json::from_str::<Value>(&fixtures("manifests", "valid")[0].text).unwrap(),
               "api": "1.0.0", "locale": "en", "layers": {"l0": true, "l1": true, "l2": false, "l3": false}, "settings": {"a": 1}}),
        json!({"t": "result", "id": 7, "ok": true, "v": {"x": [1, 2.5, null]}}),
        json!({"t": "result", "id": 7, "ok": false, "e": {"code": "EPERM", "message": "no"}}),
        json!({"t": "invoke", "id": 3, "m": "ui.event", "p": {"surface": "panel", "id": "main", "handler": "h:4", "value": true}}),
        json!({"t": "timer", "id": 12}),
        json!({"t": "shutdown"}),
    ]
    .iter()
    .map(|v| serde_json::to_vec(v).unwrap())
    .collect();
    let runtime: Vec<Vec<u8>> = [
        json!({"t": "ready"}),
        json!({"t": "call", "id": 7, "m": "storage.get", "p": {"key": "x"}}),
        json!({"t": "reply", "id": 3, "ok": true, "v": {"type": "panel"}}),
        json!({"t": "reply", "id": 3, "ok": false, "e": {"code": "EPLUGIN", "message": "boom"}}),
        json!({"t": "tree", "surface": "quickAccessTab", "id": "qam", "inst": 2, "tree": {"type": "panel"}}),
        json!({"t": "tree", "surface": "modal", "id": "m:1", "tree": {"type": "panel"}}),
        json!({"t": "timer.set", "id": 12, "ms": 250}),
        json!({"t": "timer.clear", "id": 12}),
        json!({"t": "log", "level": "warn", "msg": "é\n"}),
    ]
    .iter()
    .map(|v| serde_json::to_vec(v).unwrap())
    .collect();
    for l in &host {
        decode_line::<HostToRuntime>(l).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(l)));
    }
    for l in &runtime {
        decode_line::<RuntimeToHost>(l).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(l)));
    }
    let mut rng = Rng::new(seed(4));
    let mut decoded = 0;
    for i in 0..iters(20000) {
        let (line, is_host) = if i % 2 == 0 { (&host[i / 2 % host.len()], true) } else { (&runtime[i / 2 % runtime.len()], false) };
        let bad = damage(line, &mut rng);
        if is_host {
            if let Ok(m) = decode_line::<HostToRuntime>(&bad) {
                decoded += 1;
                let again: HostToRuntime = decode_line(&encode_line(&m).unwrap()).unwrap();
                assert_eq!(again, m, "{}", String::from_utf8_lossy(&bad));
            }
        } else if let Ok(m) = decode_line::<RuntimeToHost>(&bad) {
            decoded += 1;
            let again: RuntimeToHost = decode_line(&encode_line(&m).unwrap()).unwrap();
            assert_eq!(again, m, "{}", String::from_utf8_lossy(&bad));
        }
    }
    assert!(decoded > 100, "only {decoded} damaged lines decoded: the damage is too coarse to test round trips");
}

// ---------------------------------------------------------------------------------------------
// Broker params
// ---------------------------------------------------------------------------------------------

const BROKER_DICT: Dict = Dict {
    strings: &["x", "a.txt", "../a", "utf8", "base64", "latin1", "https://api.example.com/x", "GET", "panel", "hero", "banner", "h:1", ""],
    keys: &[
        "key",
        "value",
        "path",
        "data",
        "encoding",
        "title",
        "body",
        "durationMs",
        "url",
        "method",
        "headers",
        "bodyEncoding",
        "timeoutMs",
        "installedOnly",
        "appid",
        "kind",
        "watts",
        "level",
        "clockMhz",
        "profile",
        "percent",
        "id",
        "text",
        "args",
        "store",
        "surface",
        "names",
        "bogus",
    ],
};

#[test]
fn broker_params_fuzz_normalize_is_total_and_idempotent() {
    let samples: Vec<(&str, Value)> = vec![
        ("events.subscribe", json!({"names": ["app.started"]})),
        ("storage.set", json!({"key": "x", "value": {"a": [1]}})),
        ("secrets.set", json!({"key": "t", "value": "s"})),
        ("fs.read", json!({"path": "a.txt", "encoding": "base64"})),
        ("fs.write", json!({"path": "a.txt", "data": "hi", "encoding": "utf8"})),
        ("fs.list", json!({"path": "d"})),
        ("toasts.show", json!({"title": "Hi", "body": "b", "durationMs": 3000})),
        (
            "net.fetch",
            json!({"url": "https://api.example.com/x", "method": "POST", "headers": {"a": "b"}, "body": "x", "bodyEncoding": "utf8", "timeoutMs": 1000}),
        ),
        ("steam.apps.list", json!({"installedOnly": true})),
        ("steam.apps.details", json!({"appid": 570})),
        ("steam.artwork.set", json!({"appid": 570, "kind": "hero", "data": "AAAA"})),
        ("system.tdp.set", json!({"watts": 10})),
        ("system.gpu.set", json!({"level": "manual", "clockMhz": 1200})),
        ("system.chargeLimit.set", json!({"percent": 80})),
        ("steam.call", json!({"method": "Apps.GetAppInfo", "args": [1, "a"]})),
        ("ui.refresh", json!({"surface": "panel", "id": "main"})),
        ("plugin.info", json!({})),
    ];
    let mut rng = Rng::new(seed(5));
    let mut ok = 0;
    for i in 0..iters(10000) {
        let (name, base) = &samples[i % samples.len()];
        let p = mutant(base, &mut rng, &BROKER_DICT);
        if let Ok(n) = broker::normalize_params(name, &p) {
            ok += 1;
            assert_eq!(broker::normalize_params(name, &n).as_ref(), Ok(&n), "{name}: not idempotent for {p}");
            assert!(n.is_object(), "{name}: canonical params must be an object: {n}");
        }
    }
    assert!(ok * 20 > iters(10000), "only {ok} mutants accepted");
    // Methods with no params accept `{}` and nothing else (`null` is not an object, §5.2).
    for name in ["plugin.info", "settings.get", "storage.keys", "system.info", "display.look.clear", "system.hardware.get"] {
        assert_eq!(broker::normalize_params(name, &json!({})), Ok(json!({})));
        assert!(broker::normalize_params(name, &Value::Null).is_err(), "{name}");
        assert!(broker::normalize_params(name, &json!([])).is_err(), "{name}");
        assert!(broker::normalize_params(name, &Value::Object(Map::from_iter([("x".to_owned(), json!(1))]))).is_err());
    }
}

/// serde's derives read structs from arrays (fields by position) and internally tagged enums from
/// arrays led by the tag; the wire formats are objects only (§5.2 "one object per line", §8.2).
#[test]
fn arrays_are_never_messages_params_or_nested_objects() {
    use bathys_proto::api::{self, Request, ServerMessage};
    use bathys_proto::layers::LayerFlags;
    use bathys_proto::rpc::{FocusCtx, Invoke, RpcError};
    for line in [
        r#"["ready"]"#,
        r#"["timer.clear", 3]"#,
        r#"["call", 7, "storage.get", {"key": "x"}]"#,
        r#"["log", "info", "x"]"#,
        r#"{"t":"call","id":7,"m":"storage.get","p":["x"]}"#,
        r#"{"t":"reply","id":3,"ok":false,"e":["EPLUGIN","boom"]}"#,
    ] {
        let decoded = decode_line::<RuntimeToHost>(line.as_bytes());
        // A call with array params decodes as an envelope but its params are then refused.
        if let Ok(RuntimeToHost::Call { m, p, .. }) = &decoded {
            assert!(broker::normalize_params(m, p).is_err(), "{line}");
        } else {
            assert!(decoded.is_err(), "{line} decoded as {decoded:?}");
        }
    }
    for line in [
        r#"["timer", 5]"#,
        r#"["shutdown"]"#,
        r#"{"t":"result","id":1,"ok":false,"e":["EPERM","no"]}"#,
        r#"{"t":"init","manifest":{},"api":"1.1.0","locale":"en","layers":[true,true,false,false],"settings":{}}"#,
    ] {
        assert!(decode_line::<HostToRuntime>(line.as_bytes()).is_err(), "{line}");
    }
    assert!(broker::normalize_params("storage.get", &json!(["x"])).is_err());
    assert!(broker::normalize_params("plugin.info", &json!([])).is_err());
    assert!(broker::normalize_params("plugin.info", &json!("x")).is_err());
    assert!(Invoke::from_parts("render", json!(["panel", "main", {}])).is_err());
    assert!(Invoke::from_parts("render", json!({"surface": "panel", "id": "main", "inst": 1, "ctx": [570]})).is_err());
    let app = json!({"appid": 570, "name": "Dota 2", "isShortcut": false, "installed": true});
    assert_eq!(
        Invoke::from_parts("render", json!({"surface": "gamePageSection", "id": "notes", "inst": 1, "ctx": app})).unwrap().params()["ctx"],
        app
    );
    assert!(serde_json::from_value::<FocusCtx>(json!([570])).is_err());
    assert!(serde_json::from_value::<LayerFlags>(json!([true, true, false, false])).is_err());
    assert!(serde_json::from_value::<RpcError>(json!(["EPERM", "x"])).is_err());
    assert!(serde_json::from_value::<Request>(json!([1, "plugins.list", {}])).is_err());
    assert!(serde_json::from_value::<Request>(json!({"id": 1, "op": "plugins.list", "p": {}})).is_ok());
    assert!(serde_json::from_value::<ServerMessage>(json!([1, true, {}])).is_err());
    assert!(serde_json::from_value::<ServerMessage>(json!({"ev": "plugins.changed", "p": {}})).is_ok());
    assert!(api::parse_params::<api::ops::PluginsList>(&json!([])).is_err());
}

// ---------------------------------------------------------------------------------------------
// Revocation ranges
// ---------------------------------------------------------------------------------------------

#[test]
fn revocation_ranges_fuzz_never_panic_and_agree_with_semver_on_releases() {
    use bathys_proto::store::range_contains;
    use semver::{Version, VersionReq};
    const NUMS: &[u64] = &[0, 1, 2, 3, u64::MAX - 1, u64::MAX];
    const OPS: &[&str] = &["", "=", ">", ">=", "<", "<=", "~", "^"];
    let mut rng = Rng::new(seed(6));
    let part = |rng: &mut Rng| *rng.pick(NUMS);
    let mut checked = 0;
    for _ in 0..iters(20000) {
        let comparators: Vec<String> = (0..1 + rng.below(2))
            .map(|_| {
                let op = *rng.pick(OPS);
                match rng.below(4) {
                    0 => format!("{op}{}", part(&mut rng)),
                    1 => format!("{op}{}.{}", part(&mut rng), part(&mut rng)),
                    2 if op.is_empty() => format!("{}.{}.*", part(&mut rng), part(&mut rng)),
                    _ => format!("{op}{}.{}.{}", part(&mut rng), part(&mut rng), part(&mut rng)),
                }
            })
            .collect();
        let text = comparators.join(", ");
        let Ok(req) = VersionReq::parse(&text) else { continue };
        for _ in 0..4 {
            let mut v = Version::new(part(&mut rng), part(&mut rng), part(&mut rng));
            let release = rng.chance(70);
            if !release {
                v.pre = semver::Prerelease::new(rng.pick(&["0", "alpha", "rc.1"])).unwrap();
            }
            let covered = range_contains(&req, &v);
            if release {
                checked += 1;
                assert_eq!(covered, req.matches(&v), "{text} ∋ {v}");
            } else if req.matches(&v) {
                // Fail closed: whatever semver matches, a revocation covers.
                assert!(covered, "{text} ∋ {v}: semver matches but the revocation does not cover it");
            }
        }
    }
    assert!(checked > 1000, "only {checked} release checks");
}
