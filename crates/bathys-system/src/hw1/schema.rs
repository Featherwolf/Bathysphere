// SPDX-License-Identifier: GPL-2.0-or-later
//! `schemas/hw1.xml`, compiled in, and the comparison of a provider's introspection with it.
//!
//! What is compared, per interface of the file: every member exists with the same kind;
//! method and signal arguments have the same types and directions in the same order
//! (argument names are not part of the wire contract and are not compared); properties have
//! the same type and access, and a property is `const` (annotation
//! `org.freedesktop.DBus.Property.EmitsChangedSignal = const`) exactly when the file says so.
//! Members the file does not have are allowed: a compatible addition keeps `ApiVersion`
//! (§11.5 versioning).

use super::InterfaceCheck;
use crate::dbus_util::{parse_introspection, Interface, MemberKind, Node};

/// The Hw1 contract (MIT), verbatim.
pub const HW1_XML: &str = include_str!("../../../../schemas/hw1.xml");

const CONST_ANNOTATION: &str = "org.freedesktop.DBus.Property.EmitsChangedSignal";

fn is_const(m: &crate::dbus_util::Member) -> bool {
    m.annotations
        .iter()
        .any(|(n, v)| n == CONST_ANNOTATION && v == "const")
}

fn schema() -> Node {
    parse_introspection(HW1_XML)
}

/// The interface names of the file: the nine Hw1 interfaces at the main object, then the
/// four remotes of the `SteamOSManager` child node.
pub fn interface_names() -> (Vec<String>, Vec<String>) {
    let s = schema();
    let main = s.interfaces.iter().map(|i| i.name.clone()).collect();
    let remotes = s
        .child("SteamOSManager")
        .map(|c| c.interfaces.iter().map(|i| i.name.clone()).collect())
        .unwrap_or_default();
    (main, remotes)
}

/// Differences of `got` from the file's `want` (empty = compatible).
fn compare(want: &Interface, got: &Interface) -> Vec<String> {
    let mut problems = Vec::new();
    for w in &want.members {
        let kind = match w.kind {
            MemberKind::Method => "method",
            MemberKind::Signal => "signal",
            MemberKind::Property => "property",
        };
        let Some(g) = got.member(w.kind, &w.name) else {
            problems.push(format!("{kind} {} missing", w.name));
            continue;
        };
        match w.kind {
            MemberKind::Property => {
                if g.ty != w.ty {
                    problems.push(format!(
                        "property {} has type {:?}, the schema says {:?}",
                        w.name, g.ty, w.ty
                    ));
                }
                if g.access != w.access {
                    problems.push(format!(
                        "property {} has access {:?}, the schema says {:?}",
                        w.name, g.access, w.access
                    ));
                }
                if is_const(g) != is_const(w) {
                    problems.push(format!(
                        "property {} is {}const, the schema says {}const",
                        w.name,
                        if is_const(g) { "" } else { "not " },
                        if is_const(w) { "" } else { "not " }
                    ));
                }
            }
            MemberKind::Method | MemberKind::Signal => {
                let sig = |args: &[crate::dbus_util::Arg]| {
                    args.iter()
                        .map(|(d, _, t)| format!("{d} {t}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                if sig(&g.args) != sig(&w.args) {
                    problems.push(format!(
                        "{kind} {} has ({}), the schema says ({})",
                        w.name,
                        sig(&g.args),
                        sig(&w.args)
                    ));
                }
            }
        }
    }
    problems
}

fn check_all(want: &Node, got: Option<&Node>) -> Vec<InterfaceCheck> {
    want.interfaces
        .iter()
        .map(|w| match got.and_then(|g| g.interface(&w.name)) {
            Some(g) => InterfaceCheck {
                name: w.name.clone(),
                present: true,
                problems: compare(w, g),
            },
            None => InterfaceCheck {
                name: w.name.clone(),
                present: false,
                problems: Vec::new(),
            },
        })
        .collect()
}

/// Compare a provider's introspection of the main object (and, when given, of the
/// `SteamOSManager` child object) with the file: one entry per interface of the file.
pub fn check_introspection(main_xml: &str, remotes_xml: Option<&str>) -> Vec<InterfaceCheck> {
    let s = schema();
    let got_main = parse_introspection(main_xml);
    let mut out = check_all(&s, Some(&got_main));
    if let Some(want_child) = s.child("SteamOSManager") {
        let got_child = remotes_xml.map(parse_introspection);
        out.extend(check_all(want_child, got_child.as_ref()));
    }
    out
}

/// Compare one interface only (used before each call).
pub fn check_interface(main_xml: &str, name: &str) -> Option<InterfaceCheck> {
    let s = schema();
    let want = s.interface(name)?;
    let got = parse_introspection(main_xml);
    Some(match got.interface(name) {
        Some(g) => InterfaceCheck {
            name: name.to_string(),
            present: true,
            problems: compare(want, g),
        },
        None => InterfaceCheck {
            name: name.to_string(),
            present: false,
            problems: Vec::new(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_has_the_contract() {
        let (main, remotes) = interface_names();
        assert_eq!(main, super::super::iface::ALL.map(String::from).to_vec());
        assert_eq!(
            remotes,
            [
                "TdpLimit1",
                "GpuPerformanceLevel1",
                "GpuPowerProfile1",
                "BatteryChargeLimit1"
            ]
            .map(|n| format!("com.steampowered.SteamOSManager1.{n}"))
            .to_vec()
        );
        let s = schema();
        let members: usize = s.interfaces.iter().map(|i| i.members.len()).sum::<usize>()
            + s.children
                .iter()
                .flat_map(|c| &c.interfaces)
                .map(|i| i.members.len())
                .sum::<usize>();
        assert_eq!(members, 60);
        // The file checks clean against itself.
        for c in check_introspection(HW1_XML, Some(HW1_XML)) {
            // The child interfaces are nested in the file, so the second document's root has
            // none of them directly; only the main interfaces are compared here.
            if c.name.starts_with("io.") {
                assert!(c.present && c.problems.is_empty(), "{c:?}");
            }
        }
    }

    #[test]
    fn differences_are_reported() {
        let xml = r#"<node>
  <interface name="io.github.featherwolf.Bathysphere.Hw1.PowerLimits1">
    <property name="AvailableBoostModes" type="as" access="read"/>
    <property name="BoostMode" type="s" access="readwrite"/>
    <property name="BoostLimit" type="i" access="read"/>
    <method name="SetBoost">
      <arg name="mode" type="s" direction="in"/>
      <arg name="limit_w" type="u" direction="in"/>
      <arg name="effective_w" type="u" direction="out"/>
    </method>
    <method name="Extra"/>
  </interface>
</node>"#;
        let c = check_interface(xml, "io.github.featherwolf.Bathysphere.Hw1.PowerLimits1").unwrap();
        assert!(c.present);
        let all = c.problems.join("\n");
        assert!(all.contains("AvailableBoostModes is not const"), "{all}");
        assert!(all.contains("BoostMode has access"), "{all}");
        assert!(all.contains("BoostLimit has type"), "{all}");
        assert!(
            all.contains("method SetBoost has (in s, in u, out u)"),
            "{all}"
        );
        assert!(
            all.contains("property EffectiveBoostLimit missing"),
            "{all}"
        );
        assert!(!all.contains("Extra"), "{all}");
        let c = check_interface(xml, "io.github.featherwolf.Bathysphere.Hw1.FanMode1").unwrap();
        assert!(!c.present);
        assert!(check_interface(xml, "x.y").is_none());
    }
}
