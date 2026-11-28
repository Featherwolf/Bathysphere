// SPDX-License-Identifier: GPL-2.0-or-later
//! KeyValues text parser edge cases and serializer round trips.

mod common;

use bathys_steam::vdf::text::{parse, to_string, Object, Value, MAX_DEPTH};

fn s(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str)
}

#[test]
fn escapes() {
    let root = parse(
        r#""k" { "q" "a\"b" "path" "C:\\Program Files\\Steam" "nl" "x\ny\tz" "unknown" "a\xb" "trail" "ends\\" }"#,
    )
    .unwrap();
    let k = root.get_object("k").unwrap();
    assert_eq!(k.get_str("q"), Some("a\"b"));
    assert_eq!(k.get_str("path"), Some(r"C:\Program Files\Steam"));
    assert_eq!(k.get_str("nl"), Some("x\ny\tz"));
    assert_eq!(k.get_str("unknown"), Some(r"a\xb"), "unknown escapes keep the backslash");
    assert_eq!(k.get_str("trail"), Some("ends\\"));
}

#[test]
fn comments() {
    let src = "// header comment\n\"a\" // after key? no: comment ends the line\n{\n  \"b\" \"http://example.com/x\" // trailing\n  // \"c\" \"hidden\"\n  url http://unquoted/path\n  \"slash\" /\n}\n";
    let root = parse(src).unwrap();
    let a = root.get_object("a").unwrap();
    assert_eq!(a.get_str("b"), Some("http://example.com/x"), "// inside quotes is not a comment");
    assert_eq!(a.get_str("c"), None);
    assert_eq!(a.get_str("url"), Some("http://unquoted/path"), "// inside an unquoted token is kept");
    assert_eq!(a.get_str("slash"), Some("/"));
    assert_eq!(a.len(), 3);
}

#[test]
fn conditionals_are_kept() {
    let src = "\"root\"\n{\n\t\"win\"\t\"1\" [$WIN32]\n\t\"sect\" [!$X360||$OSX]\n\t{\n\t\t\"x\" \"y\"\n\t}\n\t\"plain\" \"2\"\n}\n";
    let root = parse(src).unwrap();
    let r = root.get_object("root").unwrap();
    let e = &r.entries()[0];
    assert_eq!((e.key.as_str(), e.condition.as_deref()), ("win", Some("$WIN32")));
    let e = &r.entries()[1];
    assert_eq!((e.key.as_str(), e.condition.as_deref()), ("sect", Some("!$X360||$OSX")));
    assert!(e.value.is_object());
    assert_eq!(r.entries()[2].condition, None);
    let again = parse(&to_string(&root)).unwrap();
    assert_eq!(again, root);
}

#[test]
fn duplicates_in_order_and_case_insensitive_lookup() {
    let root = parse("\"r\" { \"Key\" \"1\" \"other\" \"x\" \"KEY\" \"2\" \"key\" { \"n\" \"3\" } }").unwrap();
    let r = root.get_object("R").unwrap();
    assert_eq!(r.get_str("key"), Some("1"));
    let all: Vec<_> = r.get_all("kEy").collect();
    assert_eq!(all.len(), 3);
    assert_eq!(all[1].as_str(), Some("2"));
    assert!(all[2].is_object());
    assert_eq!(r.get_object("key").and_then(|o| o.get_str("n")), Some("3"), "first *section* with the key");
    assert_eq!(s(r.path(&["key", "n"])), Some("3"));
    let keys: Vec<_> = r.iter().map(|(k, _)| k).collect();
    assert_eq!(keys, ["Key", "other", "KEY", "key"]);
}

#[test]
fn bom_directives_and_multiple_roots() {
    let src = "\u{feff}#base \"other.vdf\"\n#include \"x.vdf\"\n\"a\" { }\n\"b\" \"v\"\n";
    let root = parse(src).unwrap();
    assert_eq!(root.get_str("#base"), Some("other.vdf"));
    assert_eq!(root.get_str("#include"), Some("x.vdf"));
    assert!(root.get_object("a").unwrap().is_empty());
    assert_eq!(root.get_str("b"), Some("v"));
}

#[test]
fn empty_and_whitespace() {
    assert!(parse("").unwrap().is_empty());
    assert!(parse(" \n\t // just a comment\n").unwrap().is_empty());
    assert_eq!(parse("\"k\" \"\"").unwrap().get_str("k"), Some(""));
}

#[test]
fn multiline_quoted_value() {
    let root = parse("\"k\" \"line1\nline2\"\n\"j\" \"x\"").unwrap();
    assert_eq!(root.get_str("k"), Some("line1\nline2"));
    assert_eq!(root.get_str("j"), Some("x"));
}

#[test]
fn malformed_inputs() {
    for bad in ["\"a\" {", "}", "{", "\"a\"", "\"a\" }", "\"a\" { \"b\" }", "\"unterminated", "[$X]", "\"a\" \"b\" [$X"]
    {
        assert!(parse(bad).is_err(), "should reject {bad:?}");
    }
    let deep = "\"a\" {".repeat(MAX_DEPTH + 2) + &"}".repeat(MAX_DEPTH + 2);
    let e = parse(&deep).unwrap_err();
    assert!(e.message.contains("deep"), "{e}");
    let ok = "\"a\" {".repeat(MAX_DEPTH - 1) + &"}".repeat(MAX_DEPTH - 1);
    assert!(parse(&ok).is_ok());
}

#[test]
fn serializer_round_trip_and_layout() {
    let mut inner = Object::new();
    inner.push("quote\"key", "va\\lue\twith\ttabs");
    inner.push("empty", "");
    inner.push("dup", "1");
    inner.push("dup", "2");
    inner.push("unicode", "Café ☕");
    let mut root = Object::new();
    root.push("outer", inner);
    root.push("tail", "x");
    let text = to_string(&root);
    assert!(text.starts_with("\"outer\"\n{\n\t\"quote\\\"key\"\t\t\"va\\\\lue\\twith\\ttabs\"\n"), "{text}");
    assert_eq!(parse(&text).unwrap(), root);
}

#[test]
fn mutation_helpers() {
    let mut root = parse("\"a\" { \"x\" \"1\" \"x\" \"2\" }").unwrap();
    let a = root.get_mut("a").and_then(Value::as_object_mut).unwrap();
    a.set("X", "9");
    assert_eq!(a.get_str("x"), Some("9"));
    assert_eq!(a.get_all("x").count(), 2);
    assert_eq!(a.remove("x"), 2);
    a.set("new", "n");
    assert_eq!(a.get_parsed::<String>("new").as_deref(), Some("n"));
}

#[test]
fn real_shaped_fixture_files_parse() {
    let root = common::fixtures().join("home/.local/share/Steam");
    for rel in [
        "steamapps/libraryfolders.vdf",
        "steamapps/appmanifest_228980.acf",
        "steamapps/appmanifest_1091500.acf",
        "config/loginusers.vdf",
        "userdata/39734273/config/localconfig.vdf",
    ] {
        let text = std::fs::read_to_string(root.join(rel)).unwrap();
        let doc = parse(&text).unwrap_or_else(|e| panic!("{rel}: {e}"));
        assert_eq!(parse(&to_string(&doc)).unwrap(), doc, "{rel} round trip");
    }
    let broken = std::fs::read_to_string(root.join("steamapps/appmanifest_999.acf")).unwrap();
    assert!(parse(&broken).is_err());
}
