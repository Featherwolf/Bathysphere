// SPDX-License-Identifier: GPL-2.0-or-later
//! The HTTP router of every listener (§8.1). Owner: M4.
//!
//! Order for each request: method (`GET` only, else 405); on TCP the `Host`/`Origin` rule
//! (`bathys_proto::api::check_tcp_request` with the listener's bound port, 403), the LAN path
//! allowlist (404), then authentication ([`super::auth`]; a presented but invalid credential is
//! 403); then the path:
//!
//! | path | unix socket | loopback port | LAN port |
//! |---|---|---|---|
//! | `/api/ws` | peer-cred checked client | token (bearer or the `bathysphere.token.` subprotocol; web UI) | device token the same way (paired phone); without one an *unpaired* connection that may only `remote.pair.complete` |
//! | `/`, `/app/*` | served | served (the page and its code hold no data; a presented token must be valid) | served (the pairing page) |
//! | `/plugin-assets/<id>/<path>`, `/media/<id>?u=` | served | `Authorization: Bearer` token | `Authorization: Bearer` device token |
//!
//! There are no cookies (a browser sends a 127.0.0.1 cookie to every port, other uids'
//! services included): the web UI fetches assets and media with `Authorization` and draws them
//! from `blob:` URLs. Every TCP response carries `Cross-Origin-Resource-Policy: same-origin`;
//! no response ever carries a CORS header or the token. Plugin images are served only as
//! re-encoded PNG or WebP from the media worker, and only what [`crate::broker::Media`] allows
//! (a raster package asset under `assets/`, a remote URL or `data-sha256:` reference currently
//! in a delivered tree, the icon of a pending consent's package); anything else is 404 and the
//! renderer draws its placeholder.

use std::sync::Arc;

use bytes::Bytes;
use http::{header, HeaderValue, Method, Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::WebSocketStream;

use bathys_proto::api::{check_tcp_request, lan_path_allowed, TcpPort, CORP, WS_PATH};

use super::auth::{ct_eq, single_header, Authed, Presented, Principal, Refused, WS_PROTOCOL};
use super::server::{ApiState, MAX_CLIENT_MESSAGE_BYTES};
use super::session;
use super::tcp::UnauthSlot;
use super::statics::{image_response, plain, web_content_type, web_file, web_response, Body, MAX_WEB_FILE_BYTES};
use crate::broker::ImageWant;
use crate::types::{Endpoint, ErrorCode, PluginId, RpcError};

/// Which listener a connection came through.
#[derive(Debug, Clone)]
pub enum Via {
    /// `hostd.sock`, with the peer's credentials (already checked).
    Unix {
        /// Peer uid.
        uid: u32,
        /// Peer pid.
        pid: Option<i32>,
    },
    /// The web UI port; `host` is the only `Host` it accepts.
    Loopback {
        /// `127.0.0.1:<port>`.
        host: String,
        /// The connection's place among its peer's unauthenticated ones, given back at its
        /// first authenticated request.
        slot: Option<Arc<UnauthSlot>>,
    },
    /// The LAN port (HTTPS); `host` is the interface address the connection arrived on.
    Lan {
        /// `<ip>:<port>`.
        host: String,
        /// As for [`Via::Loopback`].
        slot: Option<Arc<UnauthSlot>>,
    },
}

/// Who a request is, once checked.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Access {
    /// The unix socket.
    Unix { uid: u32, pid: Option<i32> },
    /// TCP, authenticated or not.
    Tcp { lan: bool, auth: Option<Authed> },
}

impl Access {
    fn authenticated(&self) -> bool {
        matches!(self, Access::Unix { .. } | Access::Tcp { auth: Some(_), .. })
    }
}

/// Route one request.
pub async fn route(
    state: Arc<ApiState>,
    via: Via,
    stop: watch::Receiver<bool>,
    mut req: Request<Incoming>,
) -> Response<Body> {
    let tcp = !matches!(via, Via::Unix { .. });
    let mut r = route_inner(&state, &via, stop, &mut req).await;
    if tcp {
        r.headers_mut()
            .insert(header::HeaderName::from_static("cross-origin-resource-policy"), HeaderValue::from_static(CORP));
    }
    r
}

fn forbidden() -> Response<Body> {
    plain(StatusCode::FORBIDDEN, "forbidden\n")
}

fn not_found() -> Response<Body> {
    plain(StatusCode::NOT_FOUND, "not found\n")
}

/// Check a TCP request's credentials. `Err` = refuse (403).
fn authenticate(state: &ApiState, lan: bool, p: &Presented) -> Result<Option<Authed>, Refused> {
    if p.malformed {
        return Err(Refused);
    }
    let Some(t) = p.token()? else { return Ok(None) };
    if lan {
        return match state.pairing.authenticate(state.ctx.clock(), t) {
            Some(id) => Ok(Some(Authed { who: Principal::Device(id) })),
            None => Err(Refused),
        };
    }
    let ok = state.token().is_some_and(|ours| ct_eq(ours.as_bytes(), t.as_bytes()));
    if ok {
        Ok(Some(Authed { who: Principal::Local }))
    } else {
        Err(Refused)
    }
}

/// The §8.1 `Host`/`Origin` rule for a TCP listener whose `Host` is `<ip>:<bound port>`.
pub fn tcp_host_origin_ok(lan: bool, listener_host: &str, host: Option<&str>, origin: Option<&str>) -> bool {
    let Some((ip, port)) = listener_host.rsplit_once(':') else { return false };
    let Ok(port) = port.parse::<u16>() else { return false };
    let kind = if lan { TcpPort::Lan } else { TcpPort::Loopback };
    check_tcp_request(kind, port, host, origin, &[ip]).is_ok()
}

async fn route_inner(
    state: &Arc<ApiState>,
    via: &Via,
    stop: watch::Receiver<bool>,
    req: &mut Request<Incoming>,
) -> Response<Body> {
    if req.method() != Method::GET {
        let mut r = plain(StatusCode::METHOD_NOT_ALLOWED, "method not allowed\n");
        r.headers_mut().insert(header::ALLOW, HeaderValue::from_static("GET"));
        return r;
    }
    let path = req.uri().path().to_owned();
    let query = req.uri().query().map(str::to_owned);
    let access = match via {
        Via::Unix { uid, pid } => Access::Unix { uid: *uid, pid: *pid },
        Via::Loopback { host, slot } | Via::Lan { host, slot } => {
            let lan = matches!(via, Via::Lan { .. });
            let (Ok(h), Ok(o)) =
                (single_header(req.headers(), &header::HOST), single_header(req.headers(), &header::ORIGIN))
            else {
                return forbidden();
            };
            if !tcp_host_origin_ok(lan, host, h, o) {
                return forbidden();
            }
            if lan && !lan_path_allowed(&path) {
                return not_found();
            }
            match authenticate(state, lan, &Presented::of(req.headers(), &path, query.as_deref())) {
                Ok(auth) => {
                    if auth.is_some() {
                        if let Some(s) = slot {
                            s.authenticated();
                        }
                    }
                    Access::Tcp { lan, auth }
                }
                Err(Refused) => return forbidden(),
            }
        }
    };
    if path == WS_PATH {
        let endpoint = match &access {
            Access::Unix { uid, pid } => Endpoint::Unix { uid: *uid, pid: *pid },
            Access::Tcp { lan: false, auth: Some(Authed { who: Principal::Local, .. }) } => Endpoint::Loopback,
            Access::Tcp { lan: true, auth: Some(Authed { who: Principal::Device(id), .. }) } => {
                Endpoint::Lan { device_id: Some(id.clone()) }
            }
            Access::Tcp { lan: true, auth: None } => Endpoint::Lan { device_id: None },
            _ => return forbidden(),
        };
        // An unpaired LAN session needs one of the few slots kept for pairing.
        let slot = if matches!(endpoint, Endpoint::Lan { device_id: None }) {
            match state.unpaired.clone().try_acquire_owned() {
                Ok(p) => Some(p),
                Err(_) => {
                    return plain(StatusCode::SERVICE_UNAVAILABLE, "too many unpaired connections; try again later\n")
                }
            }
        } else {
            None
        };
        return upgrade(state.clone(), endpoint, stop, req, slot);
    }
    if path == "/" || path.starts_with("/app/") {
        return web(state, &path);
    }
    if !access.authenticated() {
        return forbidden();
    }
    if let Some(rest) = path.strip_prefix("/plugin-assets/") {
        return plugin_asset(state, rest, query.as_deref()).await;
    }
    if let Some(rest) = path.strip_prefix("/media/") {
        return media(state, rest, query.as_deref()).await;
    }
    not_found()
}

fn web(state: &ApiState, path: &str) -> Response<Body> {
    let dir = state.ctx.paths().web_dir();
    let Some(file) = web_file(&dir, path) else { return not_found() };
    let Some(ct) = file.file_name().and_then(|n| n.to_str()).and_then(web_content_type) else { return not_found() };
    let bytes = match crate::util::fs::read_limited(&file, MAX_WEB_FILE_BYTES) {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(error = %e, "cannot read a web UI file");
            return not_found();
        }
    };
    web_response(bytes, ct, &state.csp)
}

fn single_query(query: Option<&str>, key: &str) -> Result<Option<String>, ()> {
    let vals: Vec<String> = url::form_urlencoded::parse(query.unwrap_or("").as_bytes())
        .filter(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
        .collect();
    match vals.len() {
        0 => Ok(None),
        1 => Ok(vals.into_iter().next()),
        _ => Err(()),
    }
}

fn image_error(e: &RpcError) -> Response<Body> {
    match e.code {
        ErrorCode::Enet => plain(StatusCode::BAD_GATEWAY, "image unavailable\n"),
        ErrorCode::Etimedout => plain(StatusCode::GATEWAY_TIMEOUT, "image unavailable\n"),
        ErrorCode::Erate | ErrorCode::Ebusy => plain(StatusCode::SERVICE_UNAVAILABLE, "image unavailable\n"),
        ErrorCode::Einternal => plain(StatusCode::INTERNAL_SERVER_ERROR, "image unavailable\n"),
        // Not allowed, not delivered, missing, refused or undecodable, or no media worker: the
        // renderer draws its placeholder.
        _ => not_found(),
    }
}

/// Raster package assets (`assets/…png|jpg|jpeg|webp`).
fn raster_asset_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    bathys_proto::rules::is_package_path(path)
        && path.starts_with("assets/")
        && [".png", ".jpg", ".jpeg", ".webp"].iter().any(|e| lower.ends_with(e))
}

async fn plugin_asset(state: &ApiState, rest: &str, query: Option<&str>) -> Response<Body> {
    let Some((id, path)) = rest.split_once('/') else { return not_found() };
    let Ok(id) = PluginId::new(id) else { return not_found() };
    if !raster_asset_path(path) {
        return not_found();
    }
    let svc = state.ctx.svc();
    let Ok(consent) = single_query(query, "consent") else { return not_found() };
    let img = match consent {
        // The icon of a package waiting for consent (not installed yet).
        Some(cid) => match svc.registry.consent_icon(&cid, &id, path).await {
            Ok(bytes) => svc.media.reencode(bytes, ImageWant::Auto).await,
            Err(e) => Err(e),
        },
        None => match svc.registry.get(&id) {
            Some(rec) => svc.media.plugin_image(&rec.ctx, &format!("asset:{path}")).await,
            None => return not_found(),
        },
    };
    match img {
        Ok(i) => image_response(&i.bytes, i.mime),
        Err(e) => image_error(&e),
    }
}

async fn media(state: &ApiState, rest: &str, query: Option<&str>) -> Response<Body> {
    let Ok(id) = PluginId::new(rest) else { return not_found() };
    let Ok(Some(u)) = single_query(query, "u") else { return not_found() };
    let svc = state.ctx.svc();
    let Some(rec) = svc.registry.get(&id) else { return not_found() };
    match svc.media.plugin_image(&rec.ctx, &u).await {
        Ok(i) => image_response(&i.bytes, i.mime),
        Err(e) => image_error(&e),
    }
}

fn header_has_token(req: &Request<Incoming>, name: header::HeaderName, token: &str) -> bool {
    req.headers()
        .get_all(name)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|t| t.trim().eq_ignore_ascii_case(token))
}

fn upgrade(
    state: Arc<ApiState>,
    endpoint: Endpoint,
    stop: watch::Receiver<bool>,
    req: &mut Request<Incoming>,
    slot: Option<tokio::sync::OwnedSemaphorePermit>,
) -> Response<Body> {
    let key = req.headers().get(header::SEC_WEBSOCKET_KEY).map(|k| k.as_bytes().to_vec());
    let version_ok = req.headers().get(header::SEC_WEBSOCKET_VERSION).is_some_and(|v| v.as_bytes() == b"13");
    let upgrade =
        header_has_token(req, header::UPGRADE, "websocket") && header_has_token(req, header::CONNECTION, "upgrade");
    let (true, Some(key), true) = (upgrade, key, version_ok) else {
        return plain(StatusCode::BAD_REQUEST, "expected a WebSocket upgrade\n");
    };
    // Select the API's subprotocol when offered: a browser that offered its token as a
    // subprotocol needs one selected, and the token one is never echoed.
    let protocol = Presented::of(req.headers(), WS_PATH, None).offers_ws_protocol;
    let on_upgrade = hyper::upgrade::on(req);
    tokio::spawn(async move {
        match on_upgrade.await {
            Ok(upgraded) => {
                let config = WebSocketConfig::default()
                    .max_message_size(Some(MAX_CLIENT_MESSAGE_BYTES))
                    .max_frame_size(Some(MAX_CLIENT_MESSAGE_BYTES));
                let ws = WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, Some(config)).await;
                session::run(state, ws, endpoint, stop).await;
                drop(slot);
            }
            Err(e) => tracing::debug!(error = %e, "WebSocket upgrade failed"),
        }
    });
    let mut r = Response::new(Full::new(Bytes::new()));
    *r.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    let h = r.headers_mut();
    h.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    h.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
    if let Ok(v) = HeaderValue::from_str(&derive_accept_key(&key)) {
        h.insert(header::SEC_WEBSOCKET_ACCEPT, v);
    }
    if protocol {
        h.insert(header::SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static(WS_PROTOCOL));
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    /// HOSTD-TCP-HOST-CHECK: proto's rule with the listener's bound port (ephemeral in tests).
    #[test]
    fn host_and_origin_follow_proto_with_the_bound_port() {
        let lo = "127.0.0.1:45001";
        assert!(tcp_host_origin_ok(false, lo, Some(lo), None));
        assert!(tcp_host_origin_ok(false, lo, Some(lo), Some("http://127.0.0.1:45001")));
        assert!(!tcp_host_origin_ok(false, lo, Some("127.0.0.1:33771"), None), "the bound port, not the default");
        assert!(!tcp_host_origin_ok(false, lo, Some("localhost:45001"), None));
        assert!(!tcp_host_origin_ok(false, lo, Some(lo), Some("https://127.0.0.1:45001")));
        assert!(!tcp_host_origin_ok(false, lo, Some(lo), Some("https://steamloopback.host")));
        assert!(!tcp_host_origin_ok(false, lo, None, None));
        let lan = "192.168.1.5:45002";
        assert!(tcp_host_origin_ok(true, lan, Some(lan), Some("https://192.168.1.5:45002")));
        assert!(!tcp_host_origin_ok(true, lan, Some(lan), Some("http://192.168.1.5:45002")));
        assert!(!tcp_host_origin_ok(true, lan, Some("192.168.1.6:45002"), None), "another interface's address");
        assert!(!tcp_host_origin_ok(true, lan, Some("rebind.example:45002"), None));
        let v6 = "[fe80::1]:45002";
        assert!(tcp_host_origin_ok(true, v6, Some(v6), None));
        // Production ports.
        assert!(tcp_host_origin_ok(false, "127.0.0.1:33771", Some("127.0.0.1:33771"), None));
    }

    #[test]
    fn raster_assets_only() {
        assert!(raster_asset_path("assets/icon.png"));
        assert!(raster_asset_path("assets/a/b.WEBP"));
        assert!(!raster_asset_path("assets/notes.json"));
        assert!(!raster_asset_path("main.js"));
        assert!(!raster_asset_path("assets/../manifest.json"));
        assert!(!raster_asset_path("assets/.hidden.png"));
    }

    #[test]
    fn single_query_values() {
        assert_eq!(
            single_query(Some("u=https%3A%2F%2Fa.example%2Fx.png"), "u"),
            Ok(Some("https://a.example/x.png".into()))
        );
        assert_eq!(single_query(Some("u=a&u=b"), "u"), Err(()));
        assert_eq!(single_query(None, "u"), Ok(None));
    }
}
