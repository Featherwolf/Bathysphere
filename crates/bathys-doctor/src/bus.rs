// SPDX-License-Identifier: GPL-2.0-or-later
//! Read-only D-Bus access for the probes.
//!
//! Every call goes to a name only after the bus daemon said the name has an owner
//! (`NameHasOwner` never starts a service), and every method call carries
//! `NO_AUTO_START` and no interactive-authorization flag, so no probe can wake a service or
//! show a password dialog. The calls are `NameHasOwner`, `Introspect`, `Properties.GetAll`,
//! logind's seat and session properties and the Hw1 provider's identity (through
//! bathys-system's read-only probes). Nothing is set and no other method is called.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bathys_system::hw1::{Hw1Control, Hw1Probe};
use bathys_system::logind::{Logind, LogindStatus};
use zbus::names::BusName;
use zbus::proxy::MethodFlags;
use zbus::Connection;

/// Which bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BusKind {
    /// The user's session bus.
    Session,
    /// The system bus.
    System,
}

impl BusKind {
    /// `session` or `system`.
    pub fn as_str(self) -> &'static str {
        match self {
            BusKind::Session => "session",
            BusKind::System => "system",
        }
    }
}

/// The read-only calls the probes make.
pub trait Bus: Send + Sync {
    /// Is the bus reachable?
    fn available(&self, bus: BusKind) -> bool;
    /// `NameHasOwner` (`None`: the bus could not be asked).
    fn name_has_owner(&self, bus: BusKind, name: &str) -> Option<bool>;
    /// `Introspect` of `path` on `name` (XML).
    fn introspect(&self, bus: BusKind, name: &str, path: &str) -> Option<String>;
    /// `Properties.GetAll(iface)`, values rendered as text (GVariant notation).
    fn get_all(&self, bus: BusKind, name: &str, path: &str, iface: &str) -> Option<BTreeMap<String, String>>;
    /// logind's seat0 and user display sessions for `uid`.
    fn logind(&self, uid: u32) -> Option<LogindStatus>;
    /// The Hw1 provider's identity, interfaces and knobs.
    fn hw1(&self) -> Option<Hw1Probe>;
}

/// Interface names (and their member names) in an introspection document.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IfaceInfo {
    /// Full interface name.
    pub name: String,
    /// `(property name, signature, access)`.
    pub properties: Vec<(String, String, String)>,
    /// Method names.
    pub methods: Vec<String>,
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let key = format!("{name}=");
    let mut rest = tag;
    while let Some(i) = rest.find(&key) {
        let before_ok = i == 0 || rest.as_bytes()[i - 1].is_ascii_whitespace();
        let after = &rest[i + key.len()..];
        if before_ok {
            let q = after.chars().next()?;
            if q == '"' || q == '\'' {
                let end = after[1..].find(q)?;
                let raw = &after[1..1 + end];
                return Some(
                    raw.replace("&quot;", "\"")
                        .replace("&apos;", "'")
                        .replace("&lt;", "<")
                        .replace("&gt;", ">")
                        .replace("&amp;", "&"),
                );
            }
        }
        rest = after;
    }
    None
}

/// Parse introspection XML (only interface, property and method elements; everything else,
/// comments included, is skipped). Anything that is not well-formed enough yields what was read
/// up to that point.
pub fn parse_introspection(xml: &str) -> Vec<IfaceInfo> {
    let mut out: Vec<IfaceInfo> = Vec::new();
    let mut cur: Option<IfaceInfo> = None;
    let mut rest = xml;
    while let Some(lt) = rest.find('<') {
        rest = &rest[lt + 1..];
        if let Some(r) = rest.strip_prefix("!--") {
            match r.find("-->") {
                Some(e) => rest = &r[e + 3..],
                None => break,
            }
            continue;
        }
        let Some(gt) = rest.find('>') else { break };
        let tag = &rest[..gt];
        rest = &rest[gt + 1..];
        let name = tag.split(|c: char| c.is_ascii_whitespace() || c == '/').next().unwrap_or("");
        match name {
            "interface" => {
                if let Some(c) = cur.take() {
                    out.push(c);
                }
                if let Some(n) = attr(tag, "name") {
                    let c = IfaceInfo { name: n, ..Default::default() };
                    if tag.ends_with('/') {
                        out.push(c);
                    } else {
                        cur = Some(c);
                    }
                }
            }
            "/interface" => {
                if let Some(c) = cur.take() {
                    out.push(c);
                }
            }
            "property" => {
                if let (Some(c), Some(n)) = (cur.as_mut(), attr(tag, "name")) {
                    c.properties.push((
                        n,
                        attr(tag, "type").unwrap_or_default(),
                        attr(tag, "access").unwrap_or_default(),
                    ));
                }
            }
            "method" => {
                if let (Some(c), Some(n)) = (cur.as_mut(), attr(tag, "name")) {
                    c.methods.push(n);
                }
            }
            _ => {}
        }
    }
    if let Some(c) = cur.take() {
        out.push(c);
    }
    out
}

/// D-Bus through zbus. Owns a small tokio runtime; call it outside any other runtime.
pub struct ZbusBus {
    rt: tokio::runtime::Runtime,
    session: Option<Connection>,
    system: Option<Connection>,
    timeout: Duration,
}

impl ZbusBus {
    /// Connect to the given addresses (`None`: the default bus from the environment; an
    /// unreachable bus is simply unavailable).
    pub fn connect(
        session: Option<&str>,
        system: Option<&str>,
        use_default_session: bool,
        use_default_system: bool,
    ) -> ZbusBus {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
        let timeout = Duration::from_secs(5);
        let session = rt.block_on(async {
            let fut = async {
                match session {
                    Some(a) => zbus::connection::Builder::address(a)?.build().await,
                    None if use_default_session => Connection::session().await,
                    None => Err(zbus::Error::Unsupported),
                }
            };
            tokio::time::timeout(timeout, fut).await.ok().and_then(Result::ok)
        });
        let system = rt.block_on(async {
            let fut = async {
                match system {
                    Some(a) => zbus::connection::Builder::address(a)?.build().await,
                    None if use_default_system => Connection::system().await,
                    None => Err(zbus::Error::Unsupported),
                }
            };
            tokio::time::timeout(timeout, fut).await.ok().and_then(Result::ok)
        });
        ZbusBus { rt, session, system, timeout }
    }

    fn conn(&self, bus: BusKind) -> Option<&Connection> {
        match bus {
            BusKind::Session => self.session.as_ref(),
            BusKind::System => self.system.as_ref(),
        }
    }

    async fn call<R>(
        conn: &Connection,
        dest: &str,
        path: &str,
        iface: &str,
        method: &str,
        body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
    ) -> Option<R>
    where
        R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
    {
        let proxy = zbus::Proxy::new(conn, dest.to_owned(), path.to_owned(), iface.to_owned()).await.ok()?;
        proxy.call_with_flags::<_, _, R>(method, MethodFlags::NoAutoStart.into(), body).await.ok().flatten()
    }
}

impl Bus for ZbusBus {
    fn available(&self, bus: BusKind) -> bool {
        self.conn(bus).is_some()
    }

    fn name_has_owner(&self, bus: BusKind, name: &str) -> Option<bool> {
        let conn = self.conn(bus)?;
        let name = BusName::try_from(name.to_owned()).ok()?;
        self.rt.block_on(async {
            let dbus = zbus::fdo::DBusProxy::new(conn).await.ok()?;
            tokio::time::timeout(self.timeout, dbus.name_has_owner(name)).await.ok()?.ok()
        })
    }

    fn introspect(&self, bus: BusKind, name: &str, path: &str) -> Option<String> {
        if self.name_has_owner(bus, name) != Some(true) {
            return None;
        }
        let conn = self.conn(bus)?;
        self.rt.block_on(async {
            tokio::time::timeout(
                self.timeout,
                Self::call::<String>(conn, name, path, "org.freedesktop.DBus.Introspectable", "Introspect", &()),
            )
            .await
            .ok()
            .flatten()
        })
    }

    fn get_all(&self, bus: BusKind, name: &str, path: &str, iface: &str) -> Option<BTreeMap<String, String>> {
        if self.name_has_owner(bus, name) != Some(true) {
            return None;
        }
        let conn = self.conn(bus)?;
        let map: std::collections::HashMap<String, zbus::zvariant::OwnedValue> = self.rt.block_on(async {
            tokio::time::timeout(
                self.timeout,
                Self::call::<std::collections::HashMap<String, zbus::zvariant::OwnedValue>>(
                    conn,
                    name,
                    path,
                    "org.freedesktop.DBus.Properties",
                    "GetAll",
                    &(iface,),
                ),
            )
            .await
            .ok()
            .flatten()
        })?;
        Some(map.into_iter().map(|(k, v)| (k, render_value(&v))).collect())
    }

    fn logind(&self, uid: u32) -> Option<LogindStatus> {
        if self.name_has_owner(BusKind::System, bathys_system::logind::BUS_NAME) != Some(true) {
            return None;
        }
        let conn = self.system.clone()?;
        self.rt.block_on(async {
            let l = Logind::with_connection(conn).with_timeout(self.timeout);
            tokio::time::timeout(self.timeout * 2, l.status(uid)).await.ok()?.ok()
        })
    }

    fn hw1(&self) -> Option<Hw1Probe> {
        if self.name_has_owner(BusKind::System, bathys_system::hw1::BUS_NAME) != Some(true) {
            return Some(Hw1Probe::default());
        }
        let conn = self.system.clone()?;
        self.rt.block_on(async {
            let c = bathys_system::hw1::Hw1Client::with_connection(conn).with_timeout(self.timeout);
            tokio::time::timeout(self.timeout * 4, c.probe()).await.ok()?.ok()
        })
    }
}

/// A value as text: strings quoted, arrays as `n "a" "b"` like busctl, numbers plain.
pub fn render_value(v: &zbus::zvariant::Value<'_>) -> String {
    use zbus::zvariant::Value as V;
    match v {
        V::Str(s) => format!("{:?}", s.as_str()),
        V::Bool(b) => b.to_string(),
        V::U8(n) => n.to_string(),
        V::I16(n) => n.to_string(),
        V::U16(n) => n.to_string(),
        V::I32(n) => n.to_string(),
        V::U32(n) => n.to_string(),
        V::I64(n) => n.to_string(),
        V::U64(n) => n.to_string(),
        V::F64(n) => n.to_string(),
        V::ObjectPath(p) => format!("{:?}", p.as_str()),
        V::Value(inner) => render_value(inner),
        V::Array(a) => {
            let items: Vec<String> = a.iter().map(render_value).collect();
            format!("{} {}", items.len(), items.join(" ")).trim_end().to_owned()
        }
        V::Structure(s) => s.fields().iter().map(render_value).collect::<Vec<_>>().join(" "),
        other => format!("{other}"),
    }
}

/// A canned bus for tests and fixtures.
#[derive(Debug, Clone, Default)]
pub struct FakeBus {
    /// Reachable buses.
    pub buses: Vec<BusKind>,
    /// Names with an owner.
    pub owned: Vec<(BusKind, String)>,
    /// Introspection XML per (bus, name, path).
    pub xml: BTreeMap<(BusKind, String, String), String>,
    /// Properties per (bus, name, interface).
    pub props: BTreeMap<(BusKind, String, String), BTreeMap<String, String>>,
    /// logind.
    pub logind: Option<LogindStatus>,
    /// Hw1.
    pub hw1: Option<Hw1Probe>,
    /// Every call made: `(method, bus, name)`.
    pub calls: Arc<std::sync::Mutex<Vec<(String, BusKind, String)>>>,
}

impl FakeBus {
    /// Both buses up, nothing on them.
    pub fn empty() -> FakeBus {
        FakeBus { buses: vec![BusKind::Session, BusKind::System], ..Default::default() }
    }

    /// Give `name` an owner on `bus`.
    pub fn own(mut self, bus: BusKind, name: &str) -> FakeBus {
        self.owned.push((bus, name.to_owned()));
        self
    }

    /// Serve introspection XML.
    pub fn with_xml(mut self, bus: BusKind, name: &str, path: &str, xml: &str) -> FakeBus {
        self.xml.insert((bus, name.to_owned(), path.to_owned()), xml.to_owned());
        self
    }

    /// Serve properties.
    pub fn with_props(mut self, bus: BusKind, name: &str, iface: &str, props: &[(&str, &str)]) -> FakeBus {
        self.props.insert(
            (bus, name.to_owned(), iface.to_owned()),
            props.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect(),
        );
        self
    }

    fn log(&self, m: &str, bus: BusKind, name: &str) {
        self.calls.lock().unwrap_or_else(|p| p.into_inner()).push((m.to_owned(), bus, name.to_owned()));
    }

    fn owned(&self, bus: BusKind, name: &str) -> bool {
        self.owned.iter().any(|(b, n)| *b == bus && n == name)
    }
}

impl Bus for FakeBus {
    fn available(&self, bus: BusKind) -> bool {
        self.buses.contains(&bus)
    }

    fn name_has_owner(&self, bus: BusKind, name: &str) -> Option<bool> {
        self.log("NameHasOwner", bus, name);
        self.available(bus).then(|| self.owned(bus, name))
    }

    fn introspect(&self, bus: BusKind, name: &str, path: &str) -> Option<String> {
        if !self.owned(bus, name) {
            return None;
        }
        self.log("Introspect", bus, name);
        self.xml.get(&(bus, name.to_owned(), path.to_owned())).cloned()
    }

    fn get_all(&self, bus: BusKind, name: &str, _path: &str, iface: &str) -> Option<BTreeMap<String, String>> {
        if !self.owned(bus, name) {
            return None;
        }
        self.log("GetAll", bus, name);
        self.props.get(&(bus, name.to_owned(), iface.to_owned())).cloned()
    }

    fn logind(&self, _uid: u32) -> Option<LogindStatus> {
        self.logind.clone()
    }

    fn hw1(&self) -> Option<Hw1Probe> {
        Some(self.hw1.clone().unwrap_or_default())
    }
}

/// One interface for [`introspection_xml`]: its name and `(kind, name, signature, access)` members.
pub type IfaceSpec<'a> = (&'a str, &'a [(&'a str, &'a str, &'a str, &'a str)]);

/// Build introspection XML for a fake service: `(interface, [(kind, name, signature, access)])`
/// with kind `property` or `method`.
pub fn introspection_xml(ifaces: &[IfaceSpec<'_>]) -> String {
    let mut s = String::from("<node>\n");
    for (name, members) in ifaces {
        s.push_str(&format!("  <interface name=\"{name}\">\n"));
        for (kind, m, sig, access) in members.iter() {
            if *kind == "property" {
                s.push_str(&format!("    <property name=\"{m}\" type=\"{sig}\" access=\"{access}\"/>\n"));
            } else {
                s.push_str(&format!("    <method name=\"{m}\"/>\n"));
            }
        }
        s.push_str("  </interface>\n");
    }
    s.push_str("</node>\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn introspection_parses() {
        let xml = introspection_xml(&[(
            "com.steampowered.SteamOSManager1.TdpLimit1",
            &[("property", "TdpLimit", "u", "readwrite"), ("method", "Reset", "", "")],
        )]);
        let i = parse_introspection(&xml);
        assert_eq!(i.len(), 1);
        assert_eq!(i[0].properties[0], ("TdpLimit".into(), "u".into(), "readwrite".into()));
        assert_eq!(i[0].methods, vec!["Reset".to_string()]);
        assert!(parse_introspection("<not xml").is_empty());
        let i = parse_introspection("<node><!-- <interface name=\"x\"> --><interface name='a.B'><method name=\"M\"><arg type=\"s\"/></method></interface><interface name=\"c.D\"/></node>");
        assert_eq!(i.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["a.B", "c.D"]);
        assert_eq!(i[0].methods, vec!["M".to_string()]);
    }

    #[test]
    fn fake_never_answers_unowned_names() {
        let b = FakeBus::empty().with_props(BusKind::Session, "a.b", "a.b.C", &[("X", "1")]);
        assert_eq!(b.get_all(BusKind::Session, "a.b", "/", "a.b.C"), None);
        let b = b.own(BusKind::Session, "a.b");
        assert_eq!(b.get_all(BusKind::Session, "a.b", "/", "a.b.C").unwrap()["X"], "1");
    }
}
