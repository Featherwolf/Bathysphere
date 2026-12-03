// SPDX-License-Identifier: MIT
//! The consent catalogue (§4.1): every line of a consent prompt, an admin-action approval and the
//! Decky import offer, with its FAQ text. `consent-lines.json` is compiled in and checked by
//! [`parse`]; [`ConsentLine`] is one line of a prompt as hostd sends it, `{id, values}`.

use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;

use serde::{Deserialize, Deserializer, Serialize};

/// Schema id of `consent-lines.json`.
pub const SCHEMA: &str = "bathysphere.consent-lines/1";
/// A line is at most this many characters besides its values.
pub const MAX_LINE_CHARS: usize = 60;
/// Words no line or FAQ text uses (§4.1: plain language; "admin", never root).
pub const JARGON: [&str; 5] = ["root", "sandbox", "cdp", "native code", "syscall"];

/// One catalogue entry: a line and its FAQ text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Stable id, also the anchor of its FAQ section.
    pub id: String,
    /// The line; `{name}` stands for a value.
    pub line: String,
    /// What it allows.
    pub allows: String,
    /// Why a plugin might need it.
    pub why: String,
    /// What Bathysphere still prevents.
    pub prevents: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    schema: String,
    lines: Vec<Entry>,
}

/// The `{name}` placeholders of `line` in order, or `None` when a brace stands alone, a name is not
/// `[a-z][a-z0-9]*` or a name appears twice.
pub fn placeholders(line: &str) -> Option<Vec<&str>> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(i) = rest.find(['{', '}']) {
        let after = rest[i..].strip_prefix('{')?;
        let name = &after[..after.find('}')?];
        let word = name.starts_with(|c: char| c.is_ascii_lowercase()) && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
        if !word || out.contains(&name) {
            return None;
        }
        out.push(name);
        rest = &after[name.len() + 1..];
    }
    Some(out)
}

fn jargon(text: &str) -> Option<&'static str> {
    let t = text.to_lowercase();
    JARGON.into_iter().find(|w| {
        t.match_indices(w).any(|(i, _)| {
            !t[..i].chars().next_back().is_some_and(char::is_alphanumeric)
                && !t[i + w.len()..].chars().next().is_some_and(char::is_alphanumeric)
        })
    })
}

/// Parse and check a catalogue: its schema id; ids of dotted words, unique; placeholders `{name}`,
/// once each; lines of at most [`MAX_LINE_CHARS`] besides their values; and text that is not blank,
/// holds no control characters and none of [`JARGON`].
pub fn parse(text: &str) -> Result<Vec<Entry>, String> {
    let f: File = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if f.schema != SCHEMA {
        return Err(format!("the schema is `{SCHEMA}`"));
    }
    let mut ids = HashSet::new();
    for e in &f.lines {
        let id = e.id.as_str();
        let word = |w: &str| w.starts_with(|c: char| c.is_ascii_lowercase()) && w.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        if !id.split('.').all(word) || !ids.insert(id) {
            return Err(format!("`{id}`: ids are dotted words, each used once"));
        }
        let names = placeholders(&e.line).ok_or_else(|| format!("`{id}`: a value is written `{{name}}`, once"))?;
        let bare = e.line.chars().count() - names.iter().map(|n| n.len() + 2).sum::<usize>();
        if bare > MAX_LINE_CHARS {
            return Err(format!("`{id}`: the line has {bare} characters besides its values, over {MAX_LINE_CHARS}"));
        }
        for t in [&e.line, &e.allows, &e.why, &e.prevents] {
            if t.trim().is_empty() || crate::rules::has_control(t) {
                return Err(format!("`{id}`: blank text or a control character"));
            }
            if let Some(w) = jargon(t) {
                return Err(format!("`{id}`: says `{w}`"));
            }
        }
    }
    Ok(f.lines)
}

/// The compiled-in catalogue, `consent-lines.json`.
pub fn catalogue() -> &'static [Entry] {
    static C: OnceLock<Vec<Entry>> = OnceLock::new();
    C.get_or_init(|| parse(include_str!("../consent-lines.json")).expect("consent-lines.json passes the catalogue checks"))
}

/// The catalogue entry `id`.
pub fn entry(id: &str) -> Option<&'static Entry> {
    catalogue().iter().find(|e| e.id == id)
}

/// A value of a prompt line: one string, or a list (hosts, paths, titles) a renderer lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LineValue {
    /// One value.
    Text(String),
    /// A list of values.
    List(Vec<String>),
}

/// One line of a prompt as hostd sends it (§4.1): a catalogue id and a value for each placeholder
/// of its line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConsentLine {
    /// Catalogue id.
    pub id: String,
    /// The line's values, by placeholder.
    pub values: BTreeMap<String, LineValue>,
}

impl ConsentLine {
    /// Is this a catalogue line with a value for each of its placeholders and no other?
    pub fn check(&self) -> Result<(), String> {
        let e = entry(&self.id).ok_or_else(|| format!("`{}` is not a catalogue line", self.id))?;
        let mut names = placeholders(&e.line).unwrap_or_default();
        names.sort_unstable();
        if !names.iter().copied().eq(self.values.keys().map(String::as_str)) {
            return Err(format!("`{}` takes the values {names:?}", self.id));
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for ConsentLine {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            id: String,
            values: BTreeMap<String, LineValue>,
        }
        let r: Raw = crate::strict::deserialize_object(d)?;
        let line = ConsentLine { id: r.id, values: r.values };
        line.check().map_err(serde::de::Error::custom)?;
        Ok(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn the_catalogue_passes_its_checks_and_is_the_spec_table() {
        let spec = include_str!("../../../docs/spec/SPEC.md");
        let s41 = &spec[spec.find("### 4.1 Consent catalogue").unwrap()..spec.find("## 5. Sandbox").unwrap()];
        let rows: Vec<(&str, &str)> = s41
            .lines()
            .filter_map(|l| l.strip_prefix("| `"))
            .map(|l| {
                let (id, rest) = l.split_once("` | ").unwrap();
                (id, rest.strip_suffix(" |").unwrap())
            })
            .collect();
        let ours: Vec<(&str, &str)> = catalogue().iter().map(|e| (e.id.as_str(), e.line.as_str())).collect();
        assert_eq!(ours, rows, "consent-lines.json and the §4.1 table list the same lines in the same order");
    }

    #[test]
    fn a_catalogue_outside_the_rules_is_refused() {
        let file = |lines: Value| json!({"schema": SCHEMA, "lines": lines}).to_string();
        let one = |id: &str, line: &str, allows: &str| json!({"id": id, "line": line, "allows": allows, "why": "w", "prevents": "p"});
        assert!(parse(&file(json!([one("a.b", "Show {hosts}", "x"), one("c-d.eF", &"x".repeat(60), "x")]))).is_ok());
        for bad in [
            file(json!([one("a", "x", "x"), one("a", "y", "y")])),
            file(json!([one("A", "x", "x")])),
            file(json!([one("a..b", "x", "x")])),
            file(json!([one("a", "Show {hosts", "x")])),
            file(json!([one("a", "Show hosts}", "x")])),
            file(json!([one("a", "Show {Hosts}", "x")])),
            file(json!([one("a", "{a} and {a}", "x")])),
            file(json!([one("a", &format!("{}{{hosts}}", "x".repeat(61)), "x")])),
            file(json!([one("a", "x", " ")])),
            file(json!([one("a", "x\u{200b}", "x")])),
            file(json!([one("a", "Runs as root", "x")])),
            file(json!([one("a", "x", "Inside the sandbox it stays.")])),
            file(json!([one("a", "x", "x")
                .as_object()
                .unwrap()
                .clone()
                .into_iter()
                .chain([("extra".to_owned(), json!(1))])
                .collect::<Value>()])),
            json!({"schema": "bathysphere.consent-lines/2", "lines": []}).to_string(),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
        assert_eq!(jargon("Rooted in plain words"), None, "whole words only");
        assert_eq!(placeholders("Set {min} to {max} W"), Some(vec!["min", "max"]));
    }

    #[test]
    fn prompt_lines_name_a_catalogue_line_and_its_values() {
        let line = |v: Value| serde_json::from_value::<ConsentLine>(v).map_err(|e| e.to_string());
        let ok = line(json!({"id": "network", "values": {"hosts": ["api.example.com", "sync.example.com"]}})).unwrap();
        assert_eq!(ok.values["hosts"], LineValue::List(vec!["api.example.com".into(), "sync.example.com".into()]));
        assert!(line(json!({"id": "hw.tdp", "values": {"max": "25", "min": "5"}})).is_ok());
        assert!(line(json!({"id": "storage", "values": {}})).is_ok());
        for bad in [
            json!({"id": "nope", "values": {}}),
            json!({"id": "network", "values": {}}),
            json!({"id": "storage", "values": {"hosts": "x"}}),
            json!({"id": "hw.tdp", "values": {"min": "5"}}),
            json!({"id": "network", "values": {"hosts": 1}}),
            json!({"id": "network", "values": {"hosts": null}}),
            json!({"id": "storage"}),
            json!({"id": "storage", "values": {}, "x": 1}),
            json!(["storage", {}]),
        ] {
            assert!(line(bad.clone()).is_err(), "{bad}");
        }
    }
}
