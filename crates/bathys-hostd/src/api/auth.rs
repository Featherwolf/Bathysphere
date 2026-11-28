// SPDX-License-Identifier: GPL-2.0-or-later
//! Who may talk to hostd (§8.1). Owner: M4.
//!
//! - **Unix socket**: the peer's credentials (`SO_PEERCRED`, read at accept) must name hostd's
//!   own uid ([`peer_allowed`]); nothing else is checked, nothing else is needed.
//! - **TCP** (loopback `127.0.0.1:33771` for the web UI, the LAN port `0.0.0.0:33772` over
//!   TLS for paired phones): a credential is `Authorization: Bearer <token>`, `?token=<token>`
//!   on `GET /` (the first page load), or, on a `/api/ws` upgrade (where browsers cannot set
//!   headers), the WebSocket subprotocol [`WS_TOKEN_PROTOCOL_PREFIX`]`<token>` offered next to
//!   [`WS_PROTOCOL`], which hostd selects. There are no cookies: a `Cookie` header is ignored,
//!   because browsers send a 127.0.0.1 cookie to every port and uid on it. On the loopback port
//!   the token is the run's token (`run/token`, new each start); on the LAN port it is a paired
//!   device's token (stored hashed, [`super::pairing`]). A presented credential that is not
//!   valid refuses the request (403) even when another one would be. `Host` and `Origin` follow
//!   `bathys_proto::api::check_tcp_request` with the listener's bound port. The token itself is
//!   never written into any response.

use http::{header, HeaderMap};

use bathys_proto::api::{TOKEN_QUERY_PARAM, WS_PATH};

/// The WebSocket subprotocol of the hostd API. A TCP client that offers
/// [`WS_TOKEN_PROTOCOL_PREFIX`]`<token>` must offer this one too: hostd selects it, so the
/// token is never echoed in the 101 response.
pub const WS_PROTOCOL: &str = "bathysphere.v1";
/// The WebSocket subprotocol that carries a TCP client's token (`bathysphere.token.<token>`).
pub const WS_TOKEN_PROTOCOL_PREFIX: &str = "bathysphere.token.";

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
    /// The `bathysphere.token.…` WebSocket subprotocol (only on `/api/ws`).
    pub ws_protocol: Option<String>,
    /// The request offers the [`WS_PROTOCOL`] subprotocol.
    pub offers_ws_protocol: bool,
    /// A credential was malformed (a repeated header, non-ASCII, not a bearer token, a token
    /// subprotocol twice or without [`WS_PROTOCOL`]).
    pub malformed: bool,
}

/// A token as hostd issues them and the subprotocol syntax allows: visible ASCII without
/// separators.
fn token_chars(t: &str) -> bool {
    !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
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
        if path == WS_PATH {
            let mut tokens = Vec::new();
            for v in headers.get_all(header::SEC_WEBSOCKET_PROTOCOL) {
                let Ok(v) = v.to_str() else {
                    p.malformed = true;
                    continue;
                };
                for proto in v.split(',').map(str::trim) {
                    if proto == WS_PROTOCOL {
                        p.offers_ws_protocol = true;
                    } else if let Some(t) = proto.strip_prefix(WS_TOKEN_PROTOCOL_PREFIX) {
                        tokens.push(t.to_owned());
                    }
                }
            }
            match tokens.len() {
                0 => {}
                1 if token_chars(&tokens[0]) && p.offers_ws_protocol => p.ws_protocol = tokens.pop(),
                _ => p.malformed = true,
            }
        }
        p
    }

    /// The token presented by bearer, query or subprotocol (any of them; all must agree).
    pub fn token(&self) -> Result<Option<&str>, Refused> {
        let mut found: Option<&str> = None;
        for t in [&self.bearer, &self.query, &self.ws_protocol].into_iter().flatten() {
            match found {
                Some(f) if f != t => return Err(Refused),
                _ => found = Some(t),
            }
        }
        Ok(found)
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
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let p = Presented::of(&h, "/", Some("token=abc&other=1"));
        assert_eq!(p.token(), Ok(Some("abc")));
        assert!(!p.malformed, "a cookie is ignored, never a credential");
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
    fn websocket_subprotocol_carries_the_token() {
        let ws = |vals: &[&'static str]| {
            let mut h = HeaderMap::new();
            for v in vals {
                h.append(header::SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static(v));
            }
            Presented::of(&h, WS_PATH, None)
        };
        let p = ws(&["bathysphere.v1, bathysphere.token.abc123"]);
        assert_eq!((p.token(), p.offers_ws_protocol, p.malformed), (Ok(Some("abc123")), true, false));
        let p = ws(&["bathysphere.token.abc123", "bathysphere.v1"]);
        assert_eq!(p.token(), Ok(Some("abc123")), "split over two headers");
        assert!(ws(&["bathysphere.token.abc123"]).malformed, "without bathysphere.v1 it would be echoed");
        assert!(ws(&["bathysphere.v1, bathysphere.token.a, bathysphere.token.b"]).malformed);
        assert!(ws(&["bathysphere.v1, bathysphere.token."]).malformed);
        assert!(ws(&["bathysphere.v1, bathysphere.token.a/b"]).malformed);
        let p = ws(&["bathysphere.v1"]);
        assert_eq!((p.token(), p.offers_ws_protocol, p.malformed), (Ok(None), true, false));
        // Only on /api/ws; a disagreeing bearer refuses.
        let mut h = HeaderMap::new();
        h.insert(header::SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static("bathysphere.v1, bathysphere.token.abc"));
        assert_eq!(Presented::of(&h, "/app/x.js", None).token(), Ok(None));
        h.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer other"));
        assert!(Presented::of(&h, WS_PATH, None).token().is_err());
    }
}
