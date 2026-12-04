// SPDX-License-Identifier: GPL-2.0-or-later
//! The reviewed action types (SPEC §12 Types): `action-types.json`, compiled in, the rules a type
//! must follow, the checks a request's `params` must pass, the command and the approval key.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::marker::PhantomData;

use regex::Regex;
use serde::de::{Deserializer, Error as _, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::files::check_root_path;

/// The type list compiled into the helper (and into hostd).
pub const SHIPPED: &str = include_str!("../action-types.json");
const SCHEMA: &str = "bathysphere.action-types/1";

/// The service properties every action runs with (§12 Running), in the order given to
/// systemd-run. A type may relax any but `RuntimeMaxSec`, which `ETIMEDOUT` is told by.
pub const PROPERTIES: [(&str, &str); 9] = [
    ("ProtectHome", "yes"),
    ("PrivateTmp", "yes"),
    ("PrivateNetwork", "yes"),
    ("InaccessiblePaths", "-/run/media -/media -/mnt -/dev/shm"),
    ("NoNewPrivileges", "yes"),
    ("RestrictSUIDSGID", "yes"),
    ("ProtectKernelModules", "yes"),
    ("ProtectKernelTunables", "yes"),
    ("RuntimeMaxSec", "300"),
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionType {
    pub id: String,
    /// Plain words for the approval prompt (§4.1); `{param}` stands for that parameter's value.
    pub description: String,
    #[serde(deserialize_with = "unique")]
    pub params: BTreeMap<String, Rule>,
    /// The fixed command: the program by absolute path, a parameter only ever a whole `{word}`.
    pub argv: Vec<String>,
    /// Every path the command reads, writes or executes.
    #[serde(deserialize_with = "unique")]
    pub paths: BTreeMap<String, Access>,
    /// The default service properties this type replaces, with the value it runs with instead.
    #[serde(deserialize_with = "unique")]
    pub relaxes: BTreeMap<String, String>,
    /// The Decky plugins, by their name in Decky's database, whose root work it covers (rule 12).
    pub unblocks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Rule {
    /// One of these strings.
    Enum(Vec<String>),
    /// An integer in `[min, max]`.
    Range([i64; 2]),
    /// A string this anchored regex matches whole.
    Regex(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    Read,
    Write,
    Exec,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    schema: String,
    types: Vec<ActionType>,
}

/// Parses a type list and checks every rule a reviewed type must follow.
pub fn parse(text: &str) -> Result<Vec<ActionType>, String> {
    let file: File = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if file.schema != SCHEMA {
        return Err(format!("schema is not {SCHEMA}"));
    }
    let mut ids = BTreeSet::new();
    for t in &file.types {
        t.check().map_err(|e| format!("{}: {e}", t.id))?;
        if !ids.insert(&t.id) {
            return Err(format!("{}: listed twice", t.id));
        }
    }
    Ok(file.types)
}

fn placeholder(word: &str) -> Option<&str> {
    word.strip_prefix('{')?.strip_suffix('}')
}

/// A parameter value as the argv word it becomes.
fn word(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn whole(pattern: &str) -> Result<Regex, String> {
    Regex::new(&format!("^(?:{pattern})$")).map_err(|e| e.to_string())
}

impl ActionType {
    fn check(&self) -> Result<(), String> {
        let id = Regex::new(r"^[a-z0-9]+(\.[a-z0-9-]+)+$").expect("literal regex");
        if !id.is_match(&self.id) {
            return Err("the id is not lowercase dotted words".into());
        }
        let marks = Regex::new(r"\{([^{}]*)\}").expect("literal regex");
        if let Some(c) = marks.captures_iter(&self.description).find(|c| !self.params.contains_key(&c[1])) {
            return Err(format!("the description names {}, which is no parameter", &c[0]));
        }
        if self.description.trim().is_empty() || marks.replace_all(&self.description, "").contains(['{', '}']) {
            return Err("the description is empty or has a stray brace".into());
        }
        let plain = |p: &str| {
            p.len() > 1
                && p.starts_with('/')
                && !p.contains(['{', '}'])
                && p[1..].split('/').all(|s| !s.is_empty() && s != "." && s != "..")
        };
        if let Some(p) = self.paths.keys().find(|p| !plain(p)) {
            return Err(format!("{p} is not a plain absolute path"));
        }
        match self.argv.first() {
            Some(program) if self.paths.get(program) == Some(&Access::Exec) => {}
            _ => return Err("argv[0] must be one of its exec paths".into()),
        }
        for w in &self.argv[1..] {
            match placeholder(w) {
                Some(p) if !self.params.contains_key(p) => {
                    return Err(format!("argv names {w}, which is no parameter"))
                }
                None if w.contains(['{', '}']) => return Err(format!("argv word {w} is not a whole parameter")),
                _ => {}
            }
        }
        if let Some(p) = self.params.keys().find(|p| !self.argv.iter().any(|w| placeholder(w) == Some(p))) {
            return Err(format!("parameter {p} is not in argv"));
        }
        for (name, rule) in &self.params {
            match rule {
                Rule::Enum(values) if values.is_empty() => return Err(format!("{name}: empty enum")),
                Rule::Range([min, max]) if min > max => return Err(format!("{name}: empty range")),
                Rule::Regex(p) if !p.starts_with('^') || !p.ends_with('$') => {
                    return Err(format!("{name}: regex not anchored"))
                }
                Rule::Regex(p) => {
                    whole(p).map_err(|e| format!("{name}: {e}"))?;
                }
                _ => {}
            }
        }
        if let Some(p) = self.relaxes.iter().find(|(name, value)| {
            *name == "RuntimeMaxSec" || value.is_empty() || !PROPERTIES.iter().any(|(n, _)| n == name)
        }) {
            return Err(format!("it cannot relax {}", p.0));
        }
        if self.unblocks.is_empty() {
            return Err("it unblocks no plugin".into());
        }
        Ok(())
    }

    /// Checks a request's `params` (§12): exactly this type's parameters, each matching its rule,
    /// none starting with `~` or `$`, and any value that names a path inside root-owned trees.
    pub fn check_params(&self, params: &BTreeMap<String, Value>) -> Result<(), String> {
        if !params.keys().eq(self.params.keys()) {
            return Err(format!("params must be exactly the parameters of {}", self.id));
        }
        for ((name, value), rule) in params.iter().zip(self.params.values()) {
            let allowed = match (rule, value) {
                (Rule::Enum(values), Value::String(s)) => values.contains(s),
                (Rule::Range([min, max]), Value::Number(n)) => n.as_i64().is_some_and(|i| *min <= i && i <= *max),
                (Rule::Regex(p), Value::String(s)) => whole(p).is_ok_and(|r| r.is_match(s)),
                _ => false,
            };
            let w = word(value);
            if !allowed {
                return Err(format!("{name}: {w} is not allowed"));
            }
            if w.starts_with(['~', '$']) {
                return Err(format!("{name}: a value may not start with ~ or $"));
            }
            if w.contains('/') {
                check_root_path(&w).map_err(|e| format!("{name}: {e}"))?;
            }
        }
        Ok(())
    }

    /// The command, with each `{param}` word replaced by its (checked) value.
    pub fn command(&self, params: &BTreeMap<String, Value>) -> Vec<String> {
        let value = |w: &String| placeholder(w).and_then(|p| params.get(p)).map(word);
        self.argv.iter().map(|w| value(w).unwrap_or_else(|| w.clone())).collect()
    }

    /// The description with each `{param}` replaced by its value, as consent and the approval
    /// prompt show it (§4.1).
    pub fn describe(&self, params: &BTreeMap<String, Value>) -> String {
        let marks = Regex::new(r"\{([^{}]*)\}").expect("literal regex");
        marks
            .replace_all(&self.description, |c: &regex::Captures| params.get(&c[1]).map(word).unwrap_or_default())
            .into_owned()
    }

    /// The approval key's hash (§12 Approval): lowercase hex SHA-256 of the compact JSON
    /// `{"params": <params>, "type": <this type's whole entry>}`, members sorted by name at
    /// every level.
    pub fn sha256(&self, params: &BTreeMap<String, Value>) -> String {
        hex::encode(Sha256::digest(json!({ "params": params, "type": self }).to_string()))
    }
}

/// Deserializes an object, refusing a member name it repeats (SPEC Conventions).
pub fn unique<'de, D, V>(d: D) -> Result<BTreeMap<String, V>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    struct Unique<V>(PhantomData<V>);
    impl<'de, V: Deserialize<'de>> Visitor<'de> for Unique<V> {
        type Value = BTreeMap<String, V>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("an object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((name, value)) = map.next_entry::<String, V>()? {
                if out.contains_key(&name) {
                    return Err(A::Error::custom(format!("repeated member {name}")));
                }
                out.insert(name, value);
            }
            Ok(out)
        }
    }
    d.deserialize_map(Unique(PhantomData))
}

#[cfg(any(test, feature = "testing"))]
pub mod tests {
    use super::*;

    /// A valid type that every rule test changes in one place.
    pub const BASE: &str = r#"{"id":"test.say","description":"Say {word}","params":{"word":{"enum":["hello","bye"]}},"argv":["/usr/bin/env","{word}"],"paths":{"/usr/bin/env":"exec","/usr":"read"},"relaxes":{},"unblocks":["test"]}"#;

    pub fn list(types: &[&str]) -> String {
        format!(r#"{{"schema":"bathysphere.action-types/1","types":[{}]}}"#, types.join(","))
    }

    pub fn with(field: &str, value: &str) -> String {
        let mut t: serde_json::Map<String, Value> = serde_json::from_str(BASE).unwrap();
        t.insert(field.into(), serde_json::from_str(value).unwrap());
        serde_json::to_string(&t).unwrap()
    }

    pub fn base() -> ActionType {
        parse(&list(&[BASE])).unwrap().remove(0)
    }

    pub fn params(json: &str) -> BTreeMap<String, Value> {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn shipped_types_follow_every_rule() {
        let types = parse(SHIPPED).unwrap();
        let ids: Vec<&str> = types.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["time.ntp-on", "time.ntp-off"]);
        assert!(types.iter().all(|t| t.relaxes.is_empty()), "no shipped type relaxes a property");
    }

    #[test]
    fn a_type_that_breaks_a_rule_is_refused() {
        let cases = [
            (r#"{"schema":"bathysphere.action-types/2","types":[]}"#.to_string(), "schema"),
            (list(&[BASE, BASE]), "listed twice"),
            (list(&[&with("id", r#""Test.say""#)]), "lowercase dotted"),
            (list(&[&with("id", r#""test""#)]), "lowercase dotted"),
            (list(&[&with("extra", "1")]), "unknown field"),
            (list(&[&with("description", r#""Say {other}""#)]), "no parameter"),
            (list(&[&with("description", r#""Say {word""#)]), "stray brace"),
            (list(&[&with("description", r#""  ""#)]), "empty"),
            (list(&[&with("paths", r#"{"/usr/bin/env":"exec","/usr/../etc":"read"}"#)]), "plain absolute"),
            (list(&[&with("paths", r#"{"/usr/bin/env":"exec","usr":"read"}"#)]), "plain absolute"),
            (list(&[&with("paths", r#"{"/usr/bin/env":"read"}"#)]), "argv[0]"),
            (list(&[&with("argv", r#"["{word}","/usr/bin/env"]"#)]), "argv[0]"),
            (list(&[&with("argv", r#"["/usr/bin/env","{word}","{nope}"]"#)]), "no parameter"),
            (list(&[&with("argv", r#"["/usr/bin/env","x{word}"]"#)]), "whole parameter"),
            (list(&[&with("argv", r#"["/usr/bin/env","hello"]"#)]), "not in argv"),
            (list(&[&with("params", r#"{"word":{"enum":[]}}"#)]), "empty enum"),
            (list(&[&with("params", r#"{"word":{"range":[2,1]}}"#)]), "empty range"),
            (list(&[&with("params", r#"{"word":{"regex":"[a-z]+"}}"#)]), "not anchored"),
            (list(&[&with("params", r#"{"word":{"regex":"^([a-z]+$"}}"#)]), "regex parse error"),
            (list(&[&with("params", r#"{"word":{"enum":["a"],"range":[1,2]}}"#)]), "expected value"),
            (list(&[&with("relaxes", r#"{"RuntimeMaxSec":"600"}"#)]), "cannot relax RuntimeMaxSec"),
            (list(&[&with("relaxes", r#"{"User":"nobody"}"#)]), "cannot relax User"),
            (list(&[&with("relaxes", r#"{"PrivateNetwork":""}"#)]), "cannot relax PrivateNetwork"),
            (list(&[&with("unblocks", "[]")]), "unblocks no plugin"),
            (
                list(&[&BASE.replace(r#""relaxes":{}"#, r#""relaxes":{"PrivateTmp":"no","PrivateTmp":"no"}"#)]),
                "repeated member PrivateTmp",
            ),
        ];
        for (text, want) in cases {
            let err = parse(&text).expect_err(&text);
            assert!(err.contains(want), "{text}: {err} (wanted {want})");
        }
        assert!(parse(&list(&[&with("relaxes", r#"{"PrivateNetwork":"no"}"#)])).is_ok());
    }

    #[test]
    fn params_must_be_exactly_the_types_parameters() {
        let t = base();
        assert!(t.check_params(&params(r#"{"word":"hello"}"#)).is_ok());
        for bad in [r#"{}"#, r#"{"word":"hello","more":"x"}"#, r#"{"other":"hello"}"#] {
            assert!(t.check_params(&params(bad)).unwrap_err().contains("exactly"), "{bad}");
        }
    }

    #[test]
    fn each_rule_kind_allows_only_its_values() {
        let t = base();
        assert!(t.check_params(&params(r#"{"word":"bye"}"#)).is_ok());
        for bad in [r#"{"word":"hullo"}"#, r#"{"word":1}"#, r#"{"word":null}"#, r#"{"word":["hello"]}"#] {
            assert!(t.check_params(&params(bad)).unwrap_err().contains("not allowed"), "{bad}");
        }
        let mut t = base();
        t.params.insert("word".into(), Rule::Range([10, 20]));
        for ok in ["10", "15", "20"] {
            assert!(t.check_params(&params(&format!(r#"{{"word":{ok}}}"#))).is_ok(), "{ok}");
        }
        for bad in ["9", "21", "15.5", "1e1", r#""15""#, "-15"] {
            assert!(t.check_params(&params(&format!(r#"{{"word":{bad}}}"#))).is_err(), "{bad}");
        }
        // The whole value must match, also where the pattern's own anchors bind one alternative.
        t.params.insert("word".into(), Rule::Regex("^a|b$".into()));
        for ok in ["a", "b"] {
            assert!(t.check_params(&params(&format!(r#"{{"word":"{ok}"}}"#))).is_ok(), "{ok}");
        }
        for bad in ["xb", "ax", "ab", "", r#"a\n"#] {
            assert!(t.check_params(&params(&format!(r#"{{"word":"{bad}"}}"#))).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_value_starting_with_tilde_or_dollar_is_refused_whatever_the_rule() {
        let mut t = base();
        t.params.insert("word".into(), Rule::Regex("^.*$".into()));
        assert!(t.check_params(&params(r#"{"word":"plain"}"#)).is_ok());
        for bad in ["~deck", "~", "$HOME", "${HOME}"] {
            let err = t.check_params(&params(&format!(r#"{{"word":"{bad}"}}"#))).unwrap_err();
            assert!(err.contains("~ or $"), "{bad}: {err}");
        }
    }

    #[test]
    fn a_value_that_names_a_path_must_be_inside_root_owned_trees() {
        let mut t = base();
        t.params.insert("word".into(), Rule::Regex("^.*$".into()));
        assert!(t.check_params(&params(r#"{"word":"/usr/bin/env"}"#)).is_ok());
        for (bad, why) in
            [("/tmp", "writable by group or others"), ("home/deck", "not an absolute path"), ("/usr/../tmp", ". or ..")]
        {
            let err = t.check_params(&params(&format!(r#"{{"word":"{bad}"}}"#))).unwrap_err();
            assert!(err.contains(why), "{bad}: {err}");
        }
    }

    #[test]
    fn the_command_puts_values_in_whole_words() {
        let mut t = base();
        t.argv = vec!["/usr/bin/env".into(), "--flag".into(), "{word}".into(), "{n}".into()];
        t.params.insert("n".into(), Rule::Range([0, 9]));
        assert_eq!(
            t.command(&params(r#"{"word":"hello world","n":7}"#)),
            ["/usr/bin/env", "--flag", "hello world", "7"]
        );
    }

    #[test]
    fn the_description_shows_the_values() {
        let mut t = base();
        t.description = "Say {word} {n} times, {word}".into();
        t.params.insert("n".into(), Rule::Range([0, 9]));
        assert_eq!(t.describe(&params(r#"{"word":"hello","n":7}"#)), "Say hello 7 times, hello");
        // One pass: a value that looks like a placeholder stays as it is.
        assert_eq!(t.describe(&params(r#"{"word":"{n}","n":7}"#)), "Say {n} 7 times, {n}");
    }

    #[test]
    fn the_approval_hash_covers_the_whole_type_and_the_params() {
        let t = base();
        let hello = params(r#"{"word":"hello"}"#);
        // The canonical document is pinned: hostd must compute the same bytes.
        let doc = r#"{"params":{"word":"hello"},"type":{"argv":["/usr/bin/env","{word}"],"description":"Say {word}","id":"test.say","params":{"word":{"enum":["hello","bye"]}},"paths":{"/usr":"read","/usr/bin/env":"exec"},"relaxes":{},"unblocks":["test"]}}"#;
        assert_eq!(t.sha256(&hello), hex::encode(Sha256::digest(doc)));
        assert_ne!(t.sha256(&hello), t.sha256(&params(r#"{"word":"bye"}"#)));
        for change in [
            ("description", r#""Greet {word}""#),
            ("unblocks", r#"["other"]"#),
            ("paths", r#"{"/usr/bin/env":"exec"}"#),
        ] {
            let other = parse(&list(&[&with(change.0, change.1)])).unwrap().remove(0);
            assert_ne!(t.sha256(&hello), other.sha256(&hello), "{change:?}");
        }
    }
}
