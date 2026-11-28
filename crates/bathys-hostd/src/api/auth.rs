// SPDX-License-Identifier: GPL-2.0-or-later
//! Who may talk to hostd (§8.1). Owner: M4.
//!
//! - **Unix socket**: the peer's credentials (`SO_PEERCRED`, read at accept) must name hostd's
//!   own uid ([`peer_allowed`]); nothing else is checked, nothing else is needed.
//! - **TCP** (loopback `127.0.0.1:33771` for the web UI, the LAN port `0.0.0.0:33772` over
//!   TLS for paired phones): every request carries a credential: `Authorization: Bearer
//!   <token>`, `?token=<token>` on `GET /` (the first page load only), or the `bathys_s` session
//!   cookie that hostd set on a `GET /` carrying a valid token. On the loopback port the token
//!   is the run's token (`run/token`, new each start); on the LAN port it is a paired device's
//!   token (stored hashed, [`super::pairing`]). A presented credential that is not valid refuses
//!   the request (403) even when another one would be. `Host` must name the listener exactly
//!   and `Origin` must be absent or equal the request's scheme and `Host`
//!   ([`check_host_origin`]). The token itself is never written into any response; the cookie
//!   carries a random session id instead.

use std::collections::HashMap;
use std::sync::Mutex;

use http::{header, HeaderMap};
use tokio::time::Instant;

use bathys_proto::api::{SESSION_COOKIE, STEAM_PAGE_ORIGIN, TOKEN_QUERY_PARAM};

use crate::util::random;

/// May a unix-socket peer with uid `peer_uid` use hostd running as `host_uid` (§8.1)?
pub fn peer_allowed(peer_uid: u32, host_uid: u32) -> bool {
    peer_uid == host_uid
}

/// Constant-time equality of two byte strings (the length is not secret).
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The `Host` value a TCP listener accepts: `127.0.0.1:<port>` on the loopback port, the IP
/// literal of the interface the connection arrived on with the LAN port (IPv6 in brackets).
pub fn host_for(addr: std::net::SocketAddr) -> String {
    match addr {
        std::net::SocketAddr::V4(a) => format!("{}:{}", a.ip(), a.port()),
        std::net::SocketAddr::V6(a) => match a.ip().to_ipv4_mapped() {
            Some(v4) => format!("{v4}:{}", a.port()),
            None => format!("[{}]:{}", a.ip(), a.port()),
        },
    }
}

/// `Host` and `Origin` of a TCP request (§8.1): `Host` must equal `expected_host`; `Origin`
/// must be absent or equal `<scheme>://<Host>`, and is never Steam's page. The same rule as
/// `bathys_proto::api::check_tcp_request`, with the listener's actual address (tests bind
/// ephemeral ports; production binds 33771 and 33772, where both agree).
pub fn check_host_origin(
    scheme: &str,
    expected_host: &str,
    host: Option<&str>,
    origin: Option<&str>,
) -> Result<(), &'static str> {
    let Some(host) = host else { return Err("missing Host") };
    if host != expected_host {
        return Err("Host does not name this listener");
    }
    if let Some(o) = origin {
        if o == STEAM_PAGE_ORIGIN || o != format!("{scheme}://{host}") {
            return Err("Origin does not match");
        }
    }
    Ok(())
}

/// A request's credentials or headers cannot be trusted: refuse it (403).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused;

/// The single value of header `name`, if it is present exactly once and is visible ASCII.
pub fn single_header<'a>(h: &'a HeaderMap, name: &header::HeaderName) -> Result<Option<&'a str>, Refused> {
    let mut it = h.get_all(name).iter();
    match (it.next(), it.next()) {
        (None, _) => Ok(None),
        (Some(v), None) => v.to_str().map(Some).map_err(|_| Refused),
        (Some(_), Some(_)) => Err(Refused),
    }
}

/// Credentials a TCP request presented.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Presented {
    /// `Authorization: Bearer …`.
    pub bearer: Option<String>,
    /// `?token=…` (only on `GET /`).
    pub query: Option<String>,
    /// Every `bathys_s` cookie value.
    pub cookies: Vec<String>,
    /// A credential header was malformed (repeated, non-ASCII, not a bearer token).
    pub malformed: bool,
}

impl Presented {
    /// Read the credentials of a request to `path` with `query`.
    pub fn of(headers: &HeaderMap, path: &str, query: Option<&str>) -> Presented {
        let mut p = Presented::default();
        match single_header(headers, &header::AUTHORIZATION) {
            Ok(Some(v)) => match v.strip_prefix("Bearer ") {
                Some(t) if !t.is_empty() && t.bytes().all(|b| b.is_ascii_graphic()) => p.bearer = Some(t.to_owned()),
                _ => p.malformed = true,
            },
            Ok(None) => {}
            Err(Refused) => p.malformed = true,
        }
        if path == "/" {
            let tokens: Vec<String> = url::form_urlencoded::parse(query.unwrap_or("").as_bytes())
                .filter(|(k, _)| k == TOKEN_QUERY_PARAM)
                .map(|(_, v)| v.into_owned())
                .collect();
            match tokens.len() {
                0 => {}
                1 => p.query = Some(tokens.into_iter().next().unwrap_or_default()),
                _ => p.malformed = true,
            }
        }
        for v in headers.get_all(header::COOKIE) {
            let Ok(v) = v.to_str() else {
                p.malformed = true;
                continue;
            };
            for part in v.split(';') {
                if let Some((k, val)) = part.trim().split_once('=') {
                    if k.trim() == SESSION_COOKIE {
                        p.cookies.push(val.trim().to_owned());
                    }
                }
            }
        }
        p
    }

    /// The token presented by bearer or query (either one; both must agree).
    pub fn token(&self) -> Result<Option<&str>, Refused> {
        match (&self.bearer, &self.query) {
            (Some(a), Some(b)) if a != b => Err(Refused),
            (Some(a), _) => Ok(Some(a)),
            (None, Some(b)) => Ok(Some(b)),
            (None, None) => Ok(None),
        }
    }
}

/// Who a TCP request is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Principal {
    /// The web UI on this device (the run's token).
    Local,
    /// A paired remote device.
    Device(String),
}

/// How a request authenticated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authed {
    /// Who.
    pub who: Principal,
    /// It presented the token (bearer or query), so a `GET /` sets a fresh session cookie.
    pub by_token: bool,
}

/// Most cookie sessions kept; the oldest is dropped beyond this.
pub const MAX_SESSIONS: usize = 256;

/// Cookie sessions (`bathys_s`): random 256-bit ids → principal, for this hostd run only.
#[derive(Debug, Default)]
pub struct Sessions {
    map: Mutex<HashMap<String, (Principal, Instant)>>,
}

impl Sessions {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, (Principal, Instant)>> {
        self.map.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A new session for `who`; returns its id.
    pub fn create(&self, who: Principal) -> std::io::Result<String> {
        let sid = random::try_hex(32)?;
        let mut m = self.lock();
        if m.len() >= MAX_SESSIONS {
            if let Some(oldest) = m.iter().min_by_key(|(_, (_, t))| *t).map(|(k, _)| k.clone()) {
                m.remove(&oldest);
            }
        }
        m.insert(sid.clone(), (who, Instant::now()));
        Ok(sid)
    }

    /// The principal of a session id.
    pub fn lookup(&self, sid: &str) -> Option<Principal> {
        self.lock().get(sid).map(|(p, _)| p.clone())
    }

    /// Forget every session of a device (revoked or expired).
    pub fn revoke_device(&self, device_id: &str) {
        self.lock().retain(|_, (p, _)| p != &Principal::Device(device_id.to_owned()));
    }

    /// Number of sessions.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// No sessions?
    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }
}

/// The `Set-Cookie` value for a new session (`Secure` on the LAN port).
pub fn session_cookie(sid: &str, secure: bool) -> String {
    format!("{SESSION_COOKIE}={sid}; HttpOnly; SameSite=Strict; Path=/{}", if secure { "; Secure" } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bathys_proto::api::{check_tcp_request, TcpPort};
    use http::HeaderValue;

    #[test]
    fn peer_cred_rule() {
        assert!(peer_allowed(1000, 1000));
        assert!(!peer_allowed(0, 1000), "root is another uid too");
        assert!(!peer_allowed(1001, 1000));
    }

    #[test]
    fn constant_time_eq() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"ab"));
    }

    #[test]
    fn host_origin_rule_matches_proto_on_production_ports() {
        let lan = ["192.168.1.5"];
        let cases: &[(TcpPort, &str, Option<&str>, Option<&str>)] = &[
            (TcpPort::Loopback, "127.0.0.1:33771", Some("127.0.0.1:33771"), None),
            (TcpPort::Loopback, "127.0.0.1:33771", Some("127.0.0.1:33771"), Some("http://127.0.0.1:33771")),
            (TcpPort::Loopback, "127.0.0.1:33771", Some("localhost:33771"), None),
            (TcpPort::Loopback, "127.0.0.1:33771", Some("127.0.0.1:33771"), Some("https://127.0.0.1:33771")),
            (TcpPort::Loopback, "127.0.0.1:33771", Some("127.0.0.1:33771"), Some("https://steamloopback.host")),
            (TcpPort::Loopback, "127.0.0.1:33771", Some("127.0.0.1:33771"), Some("http://evil.example")),
            (TcpPort::Loopback, "127.0.0.1:33771", None, None),
            (TcpPort::Lan, "192.168.1.5:33772", Some("192.168.1.5:33772"), Some("https://192.168.1.5:33772")),
            (TcpPort::Lan, "192.168.1.5:33772", Some("192.168.1.5:33772"), Some("http://192.168.1.5:33772")),
            (TcpPort::Lan, "192.168.1.5:33772", Some("rebind.example:33772"), None),
            (TcpPort::Lan, "192.168.1.5:33772", Some("192.168.1.5"), None),
        ];
        for (port, expected, host, origin) in cases {
            let scheme = if *port == TcpPort::Lan { "https" } else { "http" };
            let ours = check_host_origin(scheme, expected, *host, *origin).is_ok();
            let proto = check_tcp_request(*port, port.default_port(), *host, *origin, &lan).is_ok();
            assert_eq!(ours, proto, "{port:?} {host:?} {origin:?}");
        }
    }

    #[test]
    fn hosts_for_addresses() {
        assert_eq!(host_for("127.0.0.1:33771".parse().unwrap()), "127.0.0.1:33771");
        assert_eq!(host_for("[fe80::1]:33772".parse().unwrap()), "[fe80::1]:33772");
        assert_eq!(host_for("[::ffff:10.0.0.2]:33772".parse().unwrap()), "10.0.0.2:33772");
    }

    #[test]
    fn presented_credentials() {
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer abc"));
        h.append(header::COOKIE, HeaderValue::from_static("x=1; bathys_s=s1"));
        h.append(header::COOKIE, HeaderValue::from_static("bathys_s=s2"));
        let p = Presented::of(&h, "/", Some("token=abc&other=1"));
        assert_eq!(p.token(), Ok(Some("abc")));
        assert_eq!(p.cookies, vec!["s1", "s2"]);
        assert!(!p.malformed);
        // ?token= counts only on `/`.
        let p = Presented::of(&HeaderMap::new(), "/app/main.js", Some("token=abc"));
        assert_eq!(p.token(), Ok(None));
        // Disagreeing bearer and query, repeated tokens and other schemes are refused.
        let p = Presented::of(&h, "/", Some("token=zzz"));
        assert!(p.token().is_err());
        assert!(Presented::of(&HeaderMap::new(), "/", Some("token=a&token=b")).malformed);
        let mut basic = HeaderMap::new();
        basic.insert(header::AUTHORIZATION, HeaderValue::from_static("Basic Zm9vOmJhcg=="));
        assert!(Presented::of(&basic, "/", None).malformed);
        let mut twice = HeaderMap::new();
        twice.append(header::AUTHORIZATION, HeaderValue::from_static("Bearer a"));
        twice.append(header::AUTHORIZATION, HeaderValue::from_static("Bearer a"));
        assert!(Presented::of(&twice, "/", None).malformed);
    }

    #[test]
    fn sessions_are_random_bounded_and_revocable() {
        let s = Sessions::default();
        let a = s.create(Principal::Local).unwrap();
        let b = s.create(Principal::Device("d1".into())).unwrap();
        assert_ne!(a, b);
        assert_eq!(a.len(), 64);
        assert_eq!(s.lookup(&a), Some(Principal::Local));
        s.revoke_device("d1");
        assert_eq!(s.lookup(&b), None);
        for _ in 0..MAX_SESSIONS + 10 {
            s.create(Principal::Local).unwrap();
        }
        assert_eq!(s.len(), MAX_SESSIONS);
        assert_eq!(session_cookie("x", true), "bathys_s=x; HttpOnly; SameSite=Strict; Path=/; Secure");
    }
}
