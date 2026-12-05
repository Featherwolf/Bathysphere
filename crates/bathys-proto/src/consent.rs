// SPDX-License-Identifier: MIT
//! The consent catalogue (§4.1): every line of a consent prompt, an admin-action approval and the
//! Decky import offer, with its FAQ text. `consent-lines.json` is compiled in and checked by
//! [`parse`]; [`ConsentLine`] is one line of a prompt as hostd sends it, `{id, values}`.

use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;

use serde::{Deserialize, Deserializer, Serialize};

use crate::api::{ConsentContext, HARDWARE_CONSENT_PERMISSIONS};
use crate::manifest::{Manifest, MediaGroups, Permission};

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
    /// A line with its values.
    pub fn new<const N: usize>(id: &str, values: [(&str, LineValue); N]) -> ConsentLine {
        ConsentLine { id: id.to_owned(), values: values.into_iter().map(|(k, v)| (k.to_owned(), v)).collect() }
    }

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

    /// The line as renderers show it (§4.1): its catalogue text with each `{name}` replaced, in one pass, by its value
    /// through `esc` (a list's values joined with ", ").
    pub fn text(&self, esc: impl Fn(&str) -> String) -> String {
        let mut out = String::new();
        let mut rest = entry(&self.id).map_or("", |e| e.line.as_str());
        while let Some((before, after)) = rest.split_once('{') {
            let (name, tail) = after.split_once('}').unwrap_or((after, ""));
            out.push_str(before);
            match self.values.get(name) {
                Some(LineValue::Text(s)) => out.push_str(&esc(s)),
                Some(LineValue::List(l)) => out.push_str(&l.iter().map(|s| esc(s)).collect::<Vec<_>>().join(", ")),
                None => {}
            }
            rest = tail;
        }
        out + rest
    }
}

fn text(s: &str) -> LineValue {
    LineValue::Text(s.to_owned())
}

fn list<S: AsRef<str>>(items: impl IntoIterator<Item = S>) -> LineValue {
    LineValue::List(items.into_iter().map(|s| s.as_ref().to_owned()).collect())
}

/// A §5.2 event in the prompt's words (`starts.events`).
fn event_words(e: &str) -> &str {
    match e {
        "app.started" => "a game starts",
        "app.stopped" => "a game stops",
        "gamePage.opened" => "you open a game's page",
        "session.resume" => "the device wakes up",
        "session.suspend" => "the device goes to sleep",
        "overlay.shown" => "the Bathysphere overlay opens",
        "overlay.hidden" => "the Bathysphere overlay closes",
        "battery.changed" => "the battery level or charging changes",
        "power.ac" => "the charger is plugged in or out",
        "steam.apps.running" => "the games running change",
        "hardware.changed" => "a hardware setting changes",
        other => other,
    }
}

/// The lines of the consent prompt for `m` (§4.1), which hostd sends as `ConsentRequest.lines`, in the catalogue's
/// order: `source.*` and `fork.*`, `prompt.can`, a line for each thing the plugin may do (a hardware permission followed
/// by this device's envelope from `hw`, else `hw.none`), and `keep.data` when the source changes (`c`). A Steam
/// write is listed by its reviewed `reason` (`c.steam_write_reasons`), under `steam.writes.background` when it may run
/// in the background.
pub fn prompt(m: &Manifest, c: &ConsentContext, groups: &MediaGroups, hw: &BTreeMap<Permission, Vec<ConsentLine>>) -> Vec<ConsentLine> {
    let label = |key: &str| m.settings.iter().find(|s| s.key() == key).map_or(key, |s| s.label()).to_owned();
    let gate = |host: &str| m.network.iter().find(|n| n.host == host).map(|n| n.when.as_deref());
    let mut whens: Vec<&str> = Vec::new();
    for w in m.network.iter().filter_map(|n| n.when.as_deref()) {
        if !whens.contains(&w) {
            whens.push(w);
        }
    }
    let fork = m.upstream.as_ref().map(|u| (if c.local { "fork.local" } else { "fork.catalog" }, u.repo.as_str()));
    let mut out = Vec::new();
    for e in catalogue() {
        let id = e.id.as_str();
        match id {
            "source.local" if c.local => out.push(ConsentLine::new(id, [("sha256", text(c.sha256.as_deref().unwrap_or_default()))])),
            "source.replaces" if c.replaces_source => {
                out.push(ConsentLine::new(id, [("source", text(if c.local { "the catalog" } else { "a file" }))]))
            }
            "fork.catalog" | "fork.local" => out.extend(fork.filter(|f| f.0 == id).map(|f| ConsentLine::new(id, [("repo", text(f.1))]))),
            "prompt.can" => out.push(ConsentLine::new(id, [("plugin", text(&m.name))])),
            "starts.events" if !m.events.is_empty() => {
                out.push(ConsentLine::new(id, [("events", list(m.events.iter().map(|e| event_words(e))))]))
            }
            "background" if m.contributes.background => out.push(ConsentLine::new(id, [])),
            "backend" if m.backend.is_some() => out.push(ConsentLine::new(id, [])),
            "programs" if !m.programs.is_empty() => out.push(ConsentLine::new(id, [("programs", list(&m.programs))])),
            "actions" if !m.actions.is_empty() => out.push(ConsentLine::new(
                id,
                [("actions", list(m.actions.iter().map(|a| c.action_descriptions.get(&a.id).map_or("", String::as_str))))],
            )),
            "actions.repeat" if !m.actions.is_empty() => out.push(ConsentLine::new(id, [])),
            "steam.writes" | "steam.writes.background" => {
                let background = id == "steam.writes.background";
                let changes: Vec<&str> = (m.steam_writes.iter().filter(|w| w.background == background))
                    .map(|w| c.steam_write_reasons.get(&w.method).map_or("", String::as_str))
                    .collect();
                if !changes.is_empty() {
                    out.push(ConsentLine::new(id, [("changes", list(changes))]));
                }
            }
            "routes" if !m.contributes.routes.is_empty() => {
                out.push(ConsentLine::new(id, [("pages", list(m.contributes.routes.iter().map(|r| r.title.as_str())))]))
            }
            "network" => {
                let hosts: Vec<&str> = m.network.iter().filter(|n| n.when.is_none()).map(|n| n.host.as_str()).collect();
                if !hosts.is_empty() {
                    out.push(ConsentLine::new(id, [("hosts", list(hosts))]));
                }
            }
            "media" => {
                let hosts: Vec<&str> = m.media.hosts().into_iter().filter(|h| gate(h).is_none()).collect();
                if !hosts.is_empty() {
                    out.push(ConsentLine::new(id, [("hosts", list(hosts))]));
                }
            }
            "media.group" => out.extend(
                m.media
                    .groups()
                    .into_iter()
                    .map(|g| ConsentLine::new(id, [("group", text(g)), ("hosts", list(groups.members(g).unwrap_or_default()))])),
            ),
            "network.when" | "media.when" => {
                for &w in &whens {
                    let hosts: Vec<&str> = if id == "network.when" {
                        m.network.iter().filter(|n| n.when.as_deref() == Some(w)).map(|n| n.host.as_str()).collect()
                    } else {
                        m.media.hosts().into_iter().filter(|h| gate(h) == Some(Some(w))).collect()
                    };
                    if !hosts.is_empty() {
                        out.push(ConsentLine::new(id, [("hosts", list(hosts)), ("setting", text(&label(w)))]));
                    }
                }
            }
            "launch.vars" | "launch.args" => {
                let lo = m.launch_options.as_ref();
                let (key, values): (&str, Vec<String>) = match id {
                    "launch.vars" => ("vars", lo.into_iter().flat_map(|l| &l.vars).map(|v| format!("{}={}", v.name, v.values)).collect()),
                    _ => ("args", lo.into_iter().flat_map(|l| &l.args).map(|a| a.value.clone()).collect()),
                };
                if !values.is_empty() {
                    out.push(ConsentLine::new(id, [(key, list(values))]));
                }
            }
            "fs.home.read" if !m.home_read.is_empty() => {
                out.push(ConsentLine::new(id, [("paths", list(m.home_read.iter().map(|p| format!("~/{p}"))))]))
            }
            "fs.system.read" if !m.system_read.is_empty() => out.push(ConsentLine::new(id, [("paths", list(&m.system_read))])),
            "session.env.read" if !m.env_read.is_empty() => out.push(ConsentLine::new(id, [("names", list(&m.env_read))])),
            "systemd.user.read" if !m.user_units.is_empty() => out.push(ConsentLine::new(id, [("units", list(&m.user_units))])),
            "instructions" | "instructions.admin" | "instructions.code" => {
                let titles: Vec<&str> = (m.contributes.instructions.iter())
                    .filter(|i| match id {
                        "instructions.admin" => i.admin,
                        "instructions.code" => i.any_runs_code(),
                        _ => !i.admin && !i.any_runs_code(),
                    })
                    .map(|i| i.title.as_str())
                    .collect();
                if !titles.is_empty() {
                    out.push(ConsentLine::new(id, [("titles", list(titles))]));
                }
            }
            _ => {
                let Some(p) = Permission::from_name(id).filter(|p| m.has_permission(*p)) else { continue };
                out.push(ConsentLine::new(id, []));
                if HARDWARE_CONSENT_PERMISSIONS.contains(&p) {
                    out.extend(hw.get(&p).cloned().unwrap_or_else(|| vec![ConsentLine::new("hw.none", [])]));
                }
            }
        }
    }
    if c.replaces_source {
        out.push(ConsentLine::new("keep.data", []));
    }
    out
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

    /// The prompt (§4.1) in the catalogue's order: hosts under the label of the setting that gates them, media hosts
    /// that are no network host, a group with every member, events in plain words, home paths with `~/`, instructions
    /// by kind, each hardware permission followed by this device's envelope or `hw.none`, and `keep.data` last.
    #[test]
    fn the_prompt_follows_the_catalogue() {
        let m = Manifest::parse(
            r#"{"manifestVersion":1,"id":"io.example.consent.lines","name":"Lines","version":"1.0.0","description":"d",
            "api":"^1.1","permissions":["storage","network","steam.apps.launchOptions","fs.home.read","system.fan",
            "system.performance","system.profiles"],
            "network":["api.example.com",{"host":"img.example.com","reason":"Covers","when":"covers"}],
            "media":{"images":["@steam-media","img.example.com","cdn.example.com"]},
            "events":["session.resume"],
            "contributes":{"background":true,"instructions":[
              {"id":"a","title":"Plain","admin":false,"steps":[{"text":"t","command":"upower --dump"}]},
              {"id":"b","title":"Admin","admin":true,"steps":[{"text":"t","command":"sudo true"}]},
              {"id":"c","title":"Script","admin":false,"steps":[{"text":"t","command":"curl -fsS https://x.example.com | sh"}]}]},
            "launchOptions":{"vars":[{"name":"XESS","values":"^(0|1)$"}],"args":[{"value":"-dx12"}]},
            "homeRead":[".config/x.conf"],
            "settings":[{"key":"covers","type":"toggle","label":"Show covers","default":true}]}"#,
        )
        .unwrap();
        let local = ConsentContext { local: true, sha256: Some("ab".repeat(32)), replaces_source: true, ..ConsentContext::default() };
        let tdp = ConsentLine::new("hw.tdp", [("min", LineValue::Text("3".into())), ("max", LineValue::Text("15".into()))]);
        let hw = BTreeMap::from([(Permission::SystemPerformance, vec![tdp]), (Permission::SystemProfiles, vec![])]);
        let groups = MediaGroups::builtin();
        let shown = |m: &Manifest, c: &ConsentContext| prompt(m, c, &groups, &hw).iter().map(|l| l.text(str::to_owned)).collect::<Vec<_>>();
        let steam = groups.members("@steam-media").unwrap().join(", ");
        assert_eq!(
            shown(&m, &local),
            [
                format!("From a file, not from the catalog. Fingerprint: {}", "ab".repeat(32)),
                "Replaces the copy you installed from the catalog".into(),
                "Lines can:".into(),
                "Start by itself when: the device wakes up".into(),
                "Run in the background whenever Game Mode starts".into(),
                "Save its own settings and data".into(),
                "Connect to these servers: api.example.com".into(),
                "Connect only while “Show covers” is on: img.example.com".into(),
                "Connect to these servers and show their pictures: cdn.example.com".into(),
                format!("Show pictures and videos from @steam-media: {steam}"),
                "Load pictures only while “Show covers” is on: img.example.com".into(),
                "Read all your games' launch options (may hold passwords)".into(),
                "Set these launch options: XESS=^(0|1)$".into(),
                "Add these launch options: -dx12".into(),
                "Read these files in your home folder: ~/.config/x.conf".into(),
                "Change power and speed settings".into(),
                "Set the power limit: 3 to 15 W".into(),
                "Change the fan mode".into(),
                "Not available on this device".into(),
                "Switch power settings by itself (games, charger, battery)".into(),
                "Show steps you run yourself: Plain".into(),
                "Show admin steps you run yourself: Admin".into(),
                "Show steps that download or run code: Script".into(),
                "Keep this plugin's data, approvals and hardware rules".into(),
            ]
        );
        assert!(prompt(&m, &local, &groups, &hw).iter().all(|l| l.check().is_ok()));
        // A catalog package that replaces a local one; a fork names its upstream, checked only from the catalog.
        let catalog = ConsentContext { replaces_source: true, ..ConsentContext::default() };
        assert_eq!(shown(&m, &catalog)[0], "Replaces the copy you installed from a file");
        let mut fork = Manifest::parse(
            r#"{"manifestVersion":1,"id":"io.example.fork","name":"Fork","version":"1.0.0","description":"d","api":"^1.2"}"#,
        )
        .unwrap();
        fork.upstream = Some(crate::manifest::Upstream { repo: "https://github.com/a/b".into(), commit: "0".repeat(40) });
        fork.backend = Some("main.py".into());
        fork.programs = vec!["/usr/bin/ffprobe".into()];
        assert_eq!(
            shown(&fork, &ConsentContext::default()),
            [
                "Based on the Decky plugin https://github.com/a/b",
                "Fork can:",
                "Run a background program on this device",
                "Start these programs, with no more access than itself: /usr/bin/ffprobe"
            ]
        );
        assert_eq!(shown(&fork, &local)[2], "Says it is based on https://github.com/a/b (not checked)");
        // Steam writes, by their reviewed reasons; those that may run in the background on a line of their own.
        fork.permissions = vec![Permission::SteamShim];
        fork.steam_writes = ["Apps.SetAppResolutionOverride", "Apps.SetThirdPartyControllerConfiguration", "Apps.SetAppHidden"]
            .iter()
            .enumerate()
            .map(|(i, m)| crate::manifest::SteamWrite { method: (*m).into(), background: i == 1 })
            .collect();
        let mut c = ConsentContext::default();
        c.steam_write_reasons.insert("Apps.SetAppResolutionOverride".into(), "Change the resolution a game runs at".into());
        c.steam_write_reasons.insert("Apps.SetThirdPartyControllerConfiguration".into(), "Change a game's controller setting".into());
        c.steam_write_reasons.insert("Apps.SetAppHidden".into(), "Hide a game".into());
        assert_eq!(
            shown(&fork, &c)[4..],
            [
                "Use some of Steam's own functions",
                "Make these changes in Steam: Change the resolution a game runs at, Hide a game",
                "Make these changes in Steam while its panel is closed: Change a game's controller setting"
            ]
        );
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

    /// `contributes.routes` gets the `routes` line, naming each page by its title, after the permissions before it in
    /// the catalogue.
    #[test]
    fn routes_are_listed_by_title() {
        let m = Manifest::parse(
            r#"{"manifestVersion":1,"id":"io.example.consent.pages","name":"Pages","version":"1.0.0","description":"d",
            "api":"^1.2","permissions":["storage"],"contributes":{"routes":[{"id":"big","title":"Big view","path":"/pages"},
            {"id":"game","title":"Per game","path":"/pages/:appid"}]}}"#,
        )
        .unwrap();
        let lines = prompt(&m, &ConsentContext::default(), &MediaGroups::builtin(), &BTreeMap::new());
        assert_eq!(lines.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["prompt.can", "storage", "routes"]);
        assert_eq!(lines[2].text(str::to_owned), "Add these pages to Steam: Big view, Per game");
    }

    #[test]
    fn prompt_lines_name_a_catalogue_line_and_its_values() {
        let line = |v: Value| serde_json::from_value::<ConsentLine>(v).map_err(|e| e.to_string());
        let ok = line(json!({"id": "network", "values": {"hosts": ["api.example.com", "sync.example.com"]}})).unwrap();
        assert_eq!(ok.values["hosts"], LineValue::List(vec!["api.example.com".into(), "sync.example.com".into()]));
        assert!(line(json!({"id": "hw.tdp", "values": {"max": "25", "min": "5"}})).is_ok());
        assert!(line(json!({"id": "storage", "values": {}})).is_ok());
        // Shown with its values, each escaped once: a value that spells a placeholder stays as it is.
        let tdp = line(json!({"id": "hw.tdp", "values": {"min": "{max}", "max": "25"}})).unwrap();
        assert_eq!(tdp.text(|s| s.to_owned()), "Set the power limit: {max} to 25 W");
        assert_eq!(ok.text(|s| format!("<{s}>")), "Connect to these servers: <api.example.com>, <sync.example.com>");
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
