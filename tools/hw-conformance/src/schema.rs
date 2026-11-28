// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! `schemas/hw1.xml`, compiled in, and an exact comparison of a provider's introspection
//! with it: interfaces per object, every member with its kind, argument directions and
//! types, property type, access and `const` annotation. Members the file does not have are
//! reported separately (a compatible addition keeps `ApiVersion`, so they warn, not fail).

use std::collections::BTreeMap;

/// The Hw1 contract.
pub const HW1_XML: &str = include_str!("../../../schemas/hw1.xml");

/// One member, rendered as a comparable string: `property u read const`,
/// `method in s, out a{sv}`, `signal s, s`.
pub type Members = BTreeMap<String, String>;

/// Interfaces of one object: name → members.
pub type Object = BTreeMap<String, Members>;

/// The parsed tree: object path relative to the root (`""` for the root, `SteamOSManager`
/// for the child) → interfaces; plus each object's child node names.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Tree {
    /// Objects by relative path.
    pub objects: BTreeMap<String, Object>,
    /// Child node names of the root.
    pub children: Vec<String>,
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    while let Some(i) = rest.find(name) {
        let after = &rest[i + name.len()..];
        let before_ok = i == 0 || rest.as_bytes()[i - 1].is_ascii_whitespace();
        let a = after.trim_start();
        if before_ok && a.starts_with('=') {
            let a = a[1..].trim_start();
            let q = a.chars().next()?;
            if q == '"' || q == '\'' {
                let body = &a[1..];
                return body.find(q).map(|e| &body[..e]);
            }
        }
        rest = after;
    }
    None
}

/// Parse an introspection document.
pub fn parse(xml: &str) -> Tree {
    let mut tree = Tree::default();
    let mut path: Vec<String> = Vec::new(); // node names below the root
    let mut depth = 0usize;
    let mut iface: Option<(String, Members)> = None;
    let mut member: Option<(String, String, Vec<String>, Vec<String>)> = None; // kind, name, args, extra
    let mut rest = xml;
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after.find("-->").map_or("", |e| &after[e + 3..]);
            continue;
        }
        let Some(end) = rest.find('>') else { break };
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        if tag.starts_with('!') || tag.starts_with('?') {
            continue;
        }
        let closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        let body = tag.trim_start_matches('/').trim_end_matches('/');
        let elem = body.split_whitespace().next().unwrap_or("");
        let key = path.join("/");
        match (elem, closing) {
            ("node", false) => {
                if depth > 0 {
                    let n = attr(body, "name").unwrap_or("").to_string();
                    if depth == 1 {
                        tree.children.push(n.clone());
                    }
                    if !self_closing {
                        path.push(n);
                    }
                }
                if !self_closing {
                    depth += 1;
                }
            }
            ("node", true) => {
                depth = depth.saturating_sub(1);
                if depth > 0 {
                    path.pop();
                }
            }
            ("interface", false) => {
                let i = (attr(body, "name").unwrap_or("").to_string(), Members::new());
                if self_closing {
                    tree.objects.entry(key).or_default().insert(i.0, i.1);
                } else {
                    iface = Some(i);
                }
            }
            ("interface", true) => {
                if let Some((n, m)) = iface.take() {
                    tree.objects.entry(key).or_default().insert(n, m);
                }
            }
            ("method" | "signal" | "property", false) => {
                let name = attr(body, "name").unwrap_or("").to_string();
                let mut extra = Vec::new();
                if elem == "property" {
                    extra.push(attr(body, "type").unwrap_or("").to_string());
                    extra.push(attr(body, "access").unwrap_or("").to_string());
                }
                let m = (elem.to_string(), name, Vec::new(), extra);
                if self_closing {
                    if let Some((_, ms)) = iface.as_mut() {
                        ms.insert(m.1.clone(), render(&m));
                    }
                } else {
                    member = Some(m);
                }
            }
            ("method" | "signal" | "property", true) => {
                if let (Some(m), Some((_, ms))) = (member.take(), iface.as_mut()) {
                    ms.insert(m.1.clone(), render(&m));
                }
            }
            ("arg", false) => {
                if let Some(m) = member.as_mut() {
                    let dir = attr(body, "direction").unwrap_or(if m.0 == "method" {
                        "in"
                    } else {
                        "out"
                    });
                    let ty = attr(body, "type").unwrap_or("");
                    m.2.push(if m.0 == "signal" {
                        ty.to_string()
                    } else {
                        format!("{dir} {ty}")
                    });
                }
            }
            ("annotation", false) => {
                if let Some(m) = member.as_mut() {
                    if attr(body, "name")
                        == Some("org.freedesktop.DBus.Property.EmitsChangedSignal")
                        && attr(body, "value") == Some("const")
                    {
                        m.3.push("const".into());
                    }
                }
            }
            _ => {}
        }
    }
    tree
}

fn render(m: &(String, String, Vec<String>, Vec<String>)) -> String {
    match m.0.as_str() {
        "property" => format!("property {}", m.3.join(" ")),
        k => format!("{k} {}", m.2.join(", ")),
    }
}

/// The schema's tree.
pub fn schema() -> Tree {
    parse(HW1_XML)
}

/// Differences between `want` and `got` for one interface: `(missing or different, extra)`.
pub fn compare(iface: &str, want: &Members, got: &Members) -> (Vec<String>, Vec<String>) {
    let mut bad = Vec::new();
    let mut extra = Vec::new();
    for (name, w) in want {
        match got.get(name) {
            None => bad.push(format!("{iface}.{name} missing (schema: {w})")),
            Some(g) if g != w => {
                bad.push(format!("{iface}.{name} is `{g}`, the schema says `{w}`"))
            }
            _ => {}
        }
    }
    for (name, g) in got {
        if !want.contains_key(name) {
            extra.push(format!("{iface}.{name} (`{g}`) is not in the schema"));
        }
    }
    (bad, extra)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_shape() {
        let s = schema();
        assert_eq!(s.children, ["SteamOSManager"]);
        assert_eq!(s.objects[""].len(), 9);
        assert_eq!(s.objects["SteamOSManager"].len(), 4);
        let n: usize = s
            .objects
            .values()
            .flat_map(|o| o.values())
            .map(|m| m.len())
            .sum();
        assert_eq!(n, 60);
        let p = &s.objects[""]["io.github.featherwolf.Bathysphere.Hw1.PowerLimits1"];
        assert_eq!(p["SetBoost"], "method in s, in u, in u, out u");
        assert_eq!(p["BoostLimitMax"], "property u read const");
        assert_eq!(p["BoostMode"], "property s read");
        let prov = &s.objects[""]["io.github.featherwolf.Bathysphere.Hw1.Provider1"];
        assert_eq!(prov["Changed"], "signal s, s");
        let tdp = &s.objects["SteamOSManager"]["com.steampowered.SteamOSManager1.TdpLimit1"];
        assert_eq!(tdp["TdpLimit"], "property u readwrite");
    }

    #[test]
    fn differences() {
        let want = schema().objects[""]["io.github.featherwolf.Bathysphere.Hw1.FanMode1"].clone();
        let mut got = want.clone();
        got.insert("SetFanMode".into(), "method in u".into());
        got.remove("LastRevert");
        got.insert("Extra".into(), "property b read".into());
        let (bad, extra) = compare("FanMode1", &want, &got);
        assert_eq!(bad.len(), 2, "{bad:?}");
        assert_eq!(extra.len(), 1);
    }
}
