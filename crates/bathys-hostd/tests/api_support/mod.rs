// SPDX-License-Identifier: GPL-2.0-or-later
//! Helpers for the M4 API tests (`tests/api_*.rs`): a raw HTTP/1.1 client over TCP (and TLS),
//! a §8.2 client over a TCP WebSocket, a pinned-certificate TLS client config, and fake
//! catalog snapshots for the [`FakeStore`].

#![allow(dead_code)]

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

use bathys_hostd::registry::CatalogSnapshot;
use bathys_hostd::types::{Manifest, RpcError};
use bathys_proto::api::{Push, ServerMessage};
use bathys_proto::store::{Catalog, CatalogEntry, Review, Revocations, Rollout, TargetCustom};

/// Wait until `f` holds (checked every 20 ms), panicking with `what` after `timeout`.
pub async fn wait_for(what: &str, timeout: Duration, mut f: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + timeout;
    while !f() {
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ---------------------------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------------------------

/// One HTTP response.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    /// Status code.
    pub status: u16,
    /// Headers (lowercase names, in order).
    pub headers: Vec<(String, String)>,
    /// Body.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// The first value of a header.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// Every header name.
    pub fn names(&self) -> Vec<&str> {
        self.headers.iter().map(|(k, _)| k.as_str()).collect()
    }
}

/// Send one `GET` (with `Connection: close`) over `io` and read the whole response.
pub async fn get_over<S: AsyncRead + AsyncWrite + Unpin>(
    mut io: S,
    path: &str,
    headers: &[(&str, &str)],
) -> HttpResponse {
    let mut req = format!("GET {path} HTTP/1.1\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("Connection: close\r\n\r\n");
    io.write_all(req.as_bytes()).await.expect("write request");
    let mut raw = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(10), io.read_to_end(&mut raw)).await.expect("response in time");
    parse_response(&raw)
}

/// Parse a raw HTTP/1.1 response (`Content-Length` or close-delimited body).
pub fn parse_response(raw: &[u8]) -> HttpResponse {
    let mut hs = [httparse::EMPTY_HEADER; 64];
    let mut r = httparse::Response::new(&mut hs);
    let n = match r.parse(raw).expect("valid response") {
        httparse::Status::Complete(n) => n,
        httparse::Status::Partial => panic!("partial response: {:?}", String::from_utf8_lossy(raw)),
    };
    let headers: Vec<(String, String)> = r
        .headers
        .iter()
        .map(|h| (h.name.to_ascii_lowercase(), String::from_utf8_lossy(h.value).into_owned()))
        .collect();
    let mut body = raw[n..].to_vec();
    if let Some(len) = headers.iter().find(|(k, _)| k == "content-length").and_then(|(_, v)| v.parse::<usize>().ok()) {
        body.truncate(len);
    }
    HttpResponse { status: r.code.unwrap_or(0), headers, body }
}

/// `GET` over plain TCP.
pub async fn get(addr: SocketAddr, path: &str, headers: &[(&str, &str)]) -> HttpResponse {
    let s = TcpStream::connect(addr).await.expect("connect");
    get_over(s, path, headers).await
}

/// `Host` for an address.
pub fn host(addr: SocketAddr) -> String {
    format!("{}:{}", addr.ip(), addr.port())
}

/// The `bathys_s` cookie a response set.
pub fn session_cookie(r: &HttpResponse) -> Option<String> {
    r.headers
        .iter()
        .filter(|(k, _)| k == "set-cookie")
        .find_map(|(_, v)| v.split(';').next().and_then(|kv| kv.trim().strip_prefix("bathys_s=")).map(str::to_owned))
}

// ---------------------------------------------------------------------------------------------
// TLS
// ---------------------------------------------------------------------------------------------

/// SHA-256 of a certificate as `AA:BB:…` (what `remote.pair.start` returns).
pub fn fingerprint(der: &[u8]) -> String {
    Sha256::digest(der).iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

#[derive(Debug)]
struct Pinned {
    fingerprint: Option<String>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl rustls::client::danger::ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        match &self.fingerprint {
            Some(f) if *f != fingerprint(end_entity.as_ref()) => {
                Err(rustls::Error::General("certificate pin mismatch".into()))
            }
            _ => Ok(rustls::client::danger::ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

/// A client config that trusts exactly the certificate with `fingerprint` (any when `None`),
/// speaking only `versions`.
pub fn pinned_client(
    fingerprint: Option<String>,
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> Arc<rustls::ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(versions)
        .expect("versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned { fingerprint, provider }))
        .with_no_client_auth();
    Arc::new(cfg)
}

/// A TLS connection to `addr` with `cfg`.
pub async fn tls_connect(
    addr: SocketAddr,
    cfg: Arc<rustls::ClientConfig>,
) -> std::io::Result<tokio_rustls::client::TlsStream<TcpStream>> {
    let tcp = TcpStream::connect(addr).await?;
    let name = rustls::pki_types::ServerName::IpAddress(addr.ip().into());
    tokio_rustls::TlsConnector::from(cfg).connect(name, tcp).await
}

/// The server certificate of a TLS connection.
pub fn peer_cert(s: &tokio_rustls::client::TlsStream<TcpStream>) -> Vec<u8> {
    s.get_ref().1.peer_certificates().and_then(|c| c.first()).map(|c| c.as_ref().to_vec()).expect("a certificate")
}

// ---------------------------------------------------------------------------------------------
// WebSocket over TCP
// ---------------------------------------------------------------------------------------------

/// A §8.2 client over a TCP (or TLS) WebSocket.
pub struct WsClient<S> {
    ws: WebSocketStream<S>,
    next_id: u64,
    pushes: VecDeque<Push>,
}

/// Upgrade `io` to a WebSocket at `/api/ws` with `headers`; the HTTP status on refusal.
pub async fn ws_over<S: AsyncRead + AsyncWrite + Unpin>(
    io: S,
    host: &str,
    scheme: &str,
    headers: &[(&str, &str)],
) -> Result<WsClient<S>, u16> {
    let mut req = format!("{scheme}://{host}/api/ws").into_client_request().expect("request");
    for (k, v) in headers {
        req.headers_mut().insert(
            http::HeaderName::from_bytes(k.as_bytes()).expect("header name"),
            http::HeaderValue::from_str(v).expect("header value"),
        );
    }
    match tokio_tungstenite::client_async(req, io).await {
        Ok((ws, _)) => Ok(WsClient { ws, next_id: 1, pushes: VecDeque::new() }),
        Err(tokio_tungstenite::tungstenite::Error::Http(r)) => Err(r.status().as_u16()),
        Err(e) => panic!("WebSocket handshake failed: {e}"),
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> WsClient<S> {
    /// Send `{id, op, p}` and wait for its response.
    pub async fn request(&mut self, op: &str, p: Value) -> Result<Value, RpcError> {
        let id = self.next_id;
        self.next_id += 1;
        self.ws.send(Message::text(json!({ "id": id, "op": op, "p": p }).to_string())).await.expect("send");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            let msg = tokio::time::timeout_at(deadline, self.ws.next()).await.expect("response in time");
            let Some(Ok(Message::Text(t))) = msg else { panic!("connection ended waiting for {op}: {msg:?}") };
            match serde_json::from_str::<ServerMessage>(t.as_str()).expect("server message") {
                ServerMessage::Response(r) if r.id == id => return r.outcome.into_result(),
                ServerMessage::Response(_) => {}
                ServerMessage::Push(p) => self.pushes.push_back(p),
            }
        }
    }

    /// `hello {client: "web"}`.
    pub async fn hello_web(&mut self) -> Result<Value, RpcError> {
        self.request("hello", json!({"client": "web", "version": "test"})).await
    }

    /// The next push named `ev` within `timeout`.
    pub async fn push_named(&mut self, ev: &str, timeout: Duration) -> Option<Push> {
        if let Some(i) = self.pushes.iter().position(|p| p.ev == ev) {
            return self.pushes.remove(i);
        }
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match tokio::time::timeout_at(deadline, self.ws.next()).await {
                Err(_) => return None,
                Ok(Some(Ok(Message::Text(t)))) => {
                    if let Ok(ServerMessage::Push(p)) = serde_json::from_str::<ServerMessage>(t.as_str()) {
                        if p.ev == ev {
                            return Some(p);
                        }
                        self.pushes.push_back(p);
                    }
                }
                Ok(Some(Ok(_))) => {}
                Ok(_) => return None,
            }
        }
    }

    /// Does the server end the connection within `timeout`?
    pub async fn closed_within(&mut self, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match tokio::time::timeout_at(deadline, self.ws.next()).await {
                Err(_) => return false,
                Ok(None) | Ok(Some(Err(_))) | Ok(Some(Ok(Message::Close(_)))) => return true,
                Ok(Some(Ok(_))) => {}
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Catalog
// ---------------------------------------------------------------------------------------------

/// Target metadata of a manifest, offered to everybody.
pub fn target(m: &Manifest, percent: u8) -> TargetCustom {
    TargetCustom::from_manifest(
        m,
        "a".repeat(40),
        Review { report_target: "reviews/x.json".into(), approved_by: "maintainer".into(), date: "2026-01-01".into() },
        Rollout { percent, since: "2026-01-01".into() },
    )
}

/// A catalog snapshot listing `manifests` (several versions of a plugin are grouped) with
/// `revocations`.
pub fn snapshot(manifests: &[&Manifest], revocations: Value, fetched_at_ms: u64) -> CatalogSnapshot {
    let mut plugins: Vec<CatalogEntry> = Vec::new();
    let mut targets = Vec::new();
    for m in manifests {
        let t = target(m, 100);
        let v = t.to_catalog_version_with(m);
        targets.push(t);
        match plugins.iter_mut().find(|e| e.id == m.id) {
            Some(e) => e.versions.insert(0, v),
            None => plugins.push(CatalogEntry {
                id: m.id.clone(),
                name: m.name.clone(),
                description: m.description.clone(),
                authors: m.authors.clone(),
                categories: m.categories.clone(),
                icon: None,
                versions: vec![v],
            }),
        }
    }
    let revocations: Revocations = serde_json::from_value(revocations).expect("revocations");
    CatalogSnapshot {
        catalog: Catalog { catalog_version: 1, plugins },
        revocations,
        provider_revocations: Vec::new(),
        targets,
        fetched_at_ms,
    }
}
