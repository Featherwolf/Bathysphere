// SPDX-License-Identifier: GPL-2.0-or-later
//! Small helpers shared by the D-Bus clients.

use std::collections::BTreeSet;

/// One tag of an XML document, as far as introspection data needs.
enum Tag<'a> {
    /// `<elem attrs>` or `<elem attrs/>`.
    Open {
        elem: &'a str,
        attrs: &'a str,
        self_closing: bool,
    },
    /// `</elem>`.
    Close(&'a str),
}

/// Walk the tags of `xml`, skipping comments and `<!DOCTYPE>`/`<?xml?>` declarations.
/// Quoted attribute values may contain `>`.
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
        if inner.starts_with('!') || inner.starts_with('?') {
            continue;
        }
        let self_closing = inner.ends_with('/');
        let inner = inner.trim_end_matches('/');
        let (elem, attrs) = inner
            .split_once(|c: char| c.is_whitespace())
            .unwrap_or((inner, ""));
        if let Some(closed) = elem.strip_prefix('/') {
            return Some(Tag::Close(closed));
        }
        return Some(Tag::Open {
            elem,
            attrs,
            self_closing,
        });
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
            Tag::Open {
                elem: "node",
                self_closing,
                ..
            } => {
                if !self_closing {
                    depth += 1;
                }
            }
            Tag::Close("node") => depth = depth.saturating_sub(1),
            Tag::Open {
                elem: "interface",
                attrs,
                ..
            } if depth == 1 => {
                if let Some(name) = attribute(attrs, "name") {
                    out.insert(name.to_string());
                }
            }
            _ => {}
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
            Tag::Open {
                elem: "node",
                attrs,
                self_closing,
            } => {
                if depth == 1 {
                    if let Some(name) =
                        attribute(attrs, "name").filter(|n| !n.is_empty() && !n.starts_with('/'))
                    {
                        out.push(name.to_string());
                    }
                }
                if !self_closing {
                    depth += 1;
                }
            }
            Tag::Close("node") => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    out
}

/// What a member of an interface is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum MemberKind {
    Method,
    Signal,
    Property,
}

/// One argument of a method or signal: `(direction, name, type)`; signals have direction `out`.
pub(crate) type Arg = (String, String, String);

/// One method, signal or property, with what a contract check compares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Member {
    pub kind: MemberKind,
    pub name: String,
    /// Arguments in order (methods and signals).
    pub args: Vec<Arg>,
    /// Property type.
    pub ty: Option<String>,
    /// Property access (`read`, `write`, `readwrite`).
    pub access: Option<String>,
    /// `(name, value)` of the member's annotations, sorted.
    pub annotations: Vec<(String, String)>,
}

/// One interface of an introspected object.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Interface {
    pub name: String,
    pub members: Vec<Member>,
}

impl Interface {
    /// The member named `name` of kind `kind`.
    pub fn member(&self, kind: MemberKind, name: &str) -> Option<&Member> {
        self.members
            .iter()
            .find(|m| m.kind == kind && m.name == name)
    }
}

/// An introspected object: its interfaces and its inline or listed child nodes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Node {
    pub name: Option<String>,
    pub interfaces: Vec<Interface>,
    pub children: Vec<Node>,
}

impl Node {
    /// The interface named `name`.
    pub fn interface(&self, name: &str) -> Option<&Interface> {
        self.interfaces.iter().find(|i| i.name == name)
    }

    /// The direct child node named `name`.
    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children
            .iter()
            .find(|c| c.name.as_deref() == Some(name))
    }
}

/// Parse a whole introspection document (the D-Bus introspection format: `node` >
/// `interface` > `method`/`signal`/`property` > `arg`/`annotation`). Unknown elements are
/// skipped; a malformed document yields what could be read, never a panic.
pub(crate) fn parse_introspection(xml: &str) -> Node {
    // Stack of open nodes; the bottom one is a synthetic document node.
    let mut nodes: Vec<Node> = vec![Node::default()];
    let mut iface: Option<Interface> = None;
    let mut member: Option<Member> = None;
    for tag in tags(xml) {
        match tag {
            Tag::Open {
                elem,
                attrs,
                self_closing,
            } => {
                let name = attribute(attrs, "name").map(str::to_string);
                match elem {
                    "node" if iface.is_none() => {
                        let node = Node {
                            name,
                            ..Default::default()
                        };
                        if self_closing {
                            if let Some(top) = nodes.last_mut() {
                                top.children.push(node);
                            }
                        } else {
                            nodes.push(node);
                        }
                    }
                    "interface" if iface.is_none() => {
                        let i = Interface {
                            name: name.unwrap_or_default(),
                            members: Vec::new(),
                        };
                        if self_closing {
                            if let Some(top) = nodes.last_mut() {
                                top.interfaces.push(i);
                            }
                        } else {
                            iface = Some(i);
                        }
                    }
                    "method" | "signal" | "property" if iface.is_some() && member.is_none() => {
                        let kind = match elem {
                            "method" => MemberKind::Method,
                            "signal" => MemberKind::Signal,
                            _ => MemberKind::Property,
                        };
                        let m = Member {
                            kind,
                            name: name.unwrap_or_default(),
                            args: Vec::new(),
                            ty: attribute(attrs, "type").map(str::to_string),
                            access: attribute(attrs, "access").map(str::to_string),
                            annotations: Vec::new(),
                        };
                        if self_closing {
                            if let Some(i) = iface.as_mut() {
                                i.members.push(m);
                            }
                        } else {
                            member = Some(m);
                        }
                    }
                    "arg" => {
                        if let Some(m) = member.as_mut() {
                            let default_dir = if m.kind == MemberKind::Method {
                                "in"
                            } else {
                                "out"
                            };
                            m.args.push((
                                attribute(attrs, "direction")
                                    .unwrap_or(default_dir)
                                    .to_string(),
                                name.unwrap_or_default(),
                                attribute(attrs, "type").unwrap_or_default().to_string(),
                            ));
                        }
                    }
                    "annotation" => {
                        if let Some(m) = member.as_mut() {
                            m.annotations.push((
                                name.unwrap_or_default(),
                                attribute(attrs, "value").unwrap_or_default().to_string(),
                            ));
                            m.annotations.sort();
                        }
                    }
                    _ => {}
                }
            }
            Tag::Close(elem) => match elem {
                "method" | "signal" | "property" => {
                    if let (Some(m), Some(i)) = (member.take(), iface.as_mut()) {
                        i.members.push(m);
                    }
                }
                "interface" => {
                    member = None;
                    if let (Some(i), Some(top)) = (iface.take(), nodes.last_mut()) {
                        top.interfaces.push(i);
                    }
                }
                "node" if iface.is_none() && nodes.len() > 1 => {
                    let done = nodes.pop().unwrap_or_default();
                    if let Some(top) = nodes.last_mut() {
                        top.children.push(done);
                    }
                }
                _ => {}
            },
        }
    }
    // Close whatever a truncated document left open.
    while nodes.len() > 1 {
        let done = nodes.pop().unwrap_or_default();
        if let Some(top) = nodes.last_mut() {
            top.children.push(done);
        }
    }
    let mut doc = nodes.pop().unwrap_or_default();
    if doc.children.len() == 1 && doc.interfaces.is_empty() {
        doc.children.pop().unwrap_or_default()
    } else {
        doc
    }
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
    fn parses_members() {
        let xml = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "x">
<!-- <interface name="commented.Out"/> -->
<node name="/a/B">
  <interface name="x.y.Z1">
    <property name="Min" type="u" access="read">
      <annotation name="org.freedesktop.DBus.Property.EmitsChangedSignal" value="const"/>
    </property>
    <property name="Level" type="s" access="readwrite"/>
    <method name="Set">
      <arg name="mode" type="s" direction="in"/>
      <arg type="u" name="out_w" direction="out"/>
    </method>
    <method name="Release"><arg name="knobs" type="as"/></method>
    <signal name="Changed"><arg name="knob" type="s"/></signal>
  </interface>
  <node name="Child">
    <interface name="x.y.Inner"><property name="P" type="i" access="readwrite"/></interface>
  </node>
  <node name="Listed"/>
</node>"#;
        let n = parse_introspection(xml);
        assert_eq!(n.name.as_deref(), Some("/a/B"));
        assert_eq!(n.interfaces.len(), 1);
        let i = n.interface("x.y.Z1").unwrap();
        let min = i.member(MemberKind::Property, "Min").unwrap();
        assert_eq!(min.ty.as_deref(), Some("u"));
        assert_eq!(
            min.annotations,
            vec![(
                "org.freedesktop.DBus.Property.EmitsChangedSignal".to_string(),
                "const".to_string()
            )]
        );
        let set = i.member(MemberKind::Method, "Set").unwrap();
        assert_eq!(
            set.args,
            vec![
                ("in".into(), "mode".into(), "s".into()),
                ("out".into(), "out_w".into(), "u".into())
            ]
        );
        // A method arg without direction is "in"; a signal arg is "out".
        assert_eq!(
            i.member(MemberKind::Method, "Release").unwrap().args[0].0,
            "in"
        );
        assert_eq!(
            i.member(MemberKind::Signal, "Changed").unwrap().args[0].0,
            "out"
        );
        assert_eq!(n.children.len(), 2);
        let c = n.child("Child").unwrap();
        assert_eq!(
            c.interface("x.y.Inner").unwrap().members[0]
                .access
                .as_deref(),
            Some("readwrite")
        );
        assert!(n.child("Listed").unwrap().interfaces.is_empty());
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
            let _ = parse_introspection(xml);
        }
        for xml in [
            "<node><interface name=\"a\"><method name=\"m\"><arg name=\"x\"",
            "<node><node><node><interface name=\"a\"><property name=\"p\">",
            "</interface></method><arg name=\"x\"/><annotation name=\"y\"/>",
        ] {
            let _ = parse_introspection(xml);
        }
        assert_eq!(
            interfaces_from_introspection("<node><interface name=\"é\"></node>")
                .into_iter()
                .collect::<Vec<_>>(),
            vec!["é".to_string()]
        );
    }
}
