// SPDX-License-Identifier: GPL-2.0-or-later
//! Small helpers shared by the D-Bus clients.

use std::collections::BTreeSet;

/// One tag of an introspection document, as far as we care.
enum Tag<'a> {
    /// `<node ...>` (`self_closing` for `<node .../>`), with its `name` attribute.
    NodeOpen {
        name: Option<&'a str>,
        self_closing: bool,
    },
    /// `</node>`.
    NodeClose,
    /// `<interface name="...">` (open or self-closing).
    Interface(Option<&'a str>),
}

/// Walk the tags of `xml`, skipping comments, `<!DOCTYPE>`/`<?xml?>` declarations and every
/// element other than `node` and `interface`. Quoted attribute values may contain `>`.
fn tags(xml: &str) -> impl Iterator<Item = Tag<'_>> {
    let mut rest = xml;
    std::iter::from_fn(move || loop {
        let start = rest.find('<')?;
        rest = &rest[start..];
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after.find("-->").map_or("", |end| &after[end + 3..]);
            continue;
        }
        // Find the closing '>' outside quotes.
        let bytes = rest.as_bytes();
        let mut quote = None;
        let mut end = None;
        for (i, &b) in bytes.iter().enumerate().skip(1) {
            match (quote, b) {
                (None, b'"' | b'\'') => quote = Some(b),
                (Some(q), _) if b == q => quote = None,
                (None, b'>') => {
                    end = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let Some(end) = end else {
            rest = "";
            return None;
        };
        let inner = &rest[1..end];
        rest = &rest[end + 1..];
        let self_closing = inner.ends_with('/');
        let inner = inner.trim_end_matches('/');
        let (elem, attrs) = inner
            .split_once(|c: char| c.is_whitespace())
            .unwrap_or((inner, ""));
        match elem {
            "node" => {
                return Some(Tag::NodeOpen {
                    name: attribute(attrs, "name"),
                    self_closing,
                })
            }
            "/node" => return Some(Tag::NodeClose),
            "interface" => return Some(Tag::Interface(attribute(attrs, "name"))),
            _ => continue,
        }
    })
}

/// Interface names declared directly on the introspected object: `<interface>` elements
/// inside the document's root `<node>`, not those of inline child `<node>`s (some
/// implementations nest children's interfaces) and not text inside XML comments.
pub(crate) fn interfaces_from_introspection(xml: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut depth = 0usize;
    for tag in tags(xml) {
        match tag {
            Tag::NodeOpen { self_closing, .. } => {
                if !self_closing {
                    depth += 1;
                }
            }
            Tag::NodeClose => depth = depth.saturating_sub(1),
            Tag::Interface(Some(name)) if depth == 1 => {
                out.insert(name.to_string());
            }
            Tag::Interface(_) => {}
        }
    }
    out
}

/// Names of the direct child `<node name="...">` elements of the root node (relative
/// names only; the root `<node>` itself has no relative name).
pub(crate) fn child_nodes_from_introspection(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    for tag in tags(xml) {
        match tag {
            Tag::NodeOpen { name, self_closing } => {
                if depth == 1 {
                    if let Some(name) = name.filter(|n| !n.is_empty() && !n.starts_with('/')) {
                        out.push(name.to_string());
                    }
                }
                if !self_closing {
                    depth += 1;
                }
            }
            Tag::NodeClose => depth = depth.saturating_sub(1),
            Tag::Interface(_) => {}
        }
    }
    out
}

/// Value of attribute `attr` in a tag's attribute text (both quote styles).
fn attribute<'a>(attrs: &'a str, attr: &str) -> Option<&'a str> {
    let mut rest = attrs;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return None;
        }
        let eq = rest.find('=')?;
        let key = rest[..eq].trim();
        let after = rest[eq + 1..].trim_start();
        let quote = after.chars().next()?;
        if quote != '"' && quote != '\'' {
            return None;
        }
        let body = &after[1..];
        let end = body.find(quote)?;
        if key == attr {
            return Some(&body[..end]);
        }
        rest = &body[end + 1..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_interfaces() {
        let xml = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="org.freedesktop.DBus.Properties">
    <method name="Get"><arg type="s" name="interface_name" direction="in"/></method>
  </interface>
  <interface  name='com.steampowered.SteamOSManager1.TdpLimit1'>
    <property name="TdpLimit" type="u" access="readwrite"/>
  </interface>
  <interfaceX name="bogus"/>
  <node name="child"/>
</node>"#;
        assert_eq!(
            child_nodes_from_introspection(xml),
            vec!["child".to_string()]
        );
        let set = interfaces_from_introspection(xml);
        assert_eq!(
            set.into_iter().collect::<Vec<_>>(),
            vec![
                "com.steampowered.SteamOSManager1.TdpLimit1".to_string(),
                "org.freedesktop.DBus.Properties".to_string()
            ]
        );
    }

    #[test]
    fn ignores_comments_and_nested_children() {
        // zbus can emit rustdoc text as XML comments; some services inline child nodes.
        let xml = r#"<node name="/com/steampowered/SteamOSManager1">
  <!-- Docs: <interface name="com.steampowered.SteamOSManager1.TdpLimit1"> -->
  <interface name="com.steampowered.SteamOSManager1.GpuPerformanceLevel1">
    <annotation name="x" value="a > b"/>
  </interface>
  <node name="Job0">
    <interface name="com.steampowered.SteamOSManager1.BatteryChargeLimit1"/>
    <node name="Grandchild"/>
  </node>
  <node name='CompositeDevice3'/>
</node>"#;
        assert_eq!(
            interfaces_from_introspection(xml)
                .into_iter()
                .collect::<Vec<_>>(),
            vec!["com.steampowered.SteamOSManager1.GpuPerformanceLevel1".to_string()]
        );
        assert_eq!(
            child_nodes_from_introspection(xml),
            vec!["Job0".to_string(), "CompositeDevice3".to_string()]
        );
    }

    #[test]
    fn malformed_input_does_not_panic() {
        for xml in [
            "",
            "<",
            "<node",
            "<node name=\"x",
            "<!-- unterminated",
            "</node></node><interface name=\"a\">",
            "<node><interface name=>",
            "<node><interface name=\"é\u{1F600}\"></node>",
            "<<<>>>",
        ] {
            let _ = interfaces_from_introspection(xml);
            let _ = child_nodes_from_introspection(xml);
        }
        assert_eq!(
            interfaces_from_introspection("<node><interface name=\"é\"></node>")
                .into_iter()
                .collect::<Vec<_>>(),
            vec!["é".to_string()]
        );
    }
}
