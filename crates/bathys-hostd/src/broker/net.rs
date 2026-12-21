// SPDX-License-Identifier: GPL-2.0-or-later
//! `net.fetch` (§5.4) and the egress code remote media shares ([`Egress`]). Owner: M2.
//!
//! The order of checks, all fail closed:
//! 1. the params (proto): `https://` only, ≤ 2,048 bytes, no userinfo, port 443 only, method,
//!    header names and values, body size, timeout, `saveTo` syntax (`EINVAL`/`EQUOTA`);
//! 2. the host equals a manifest `network` host or a non-group `media` host (ASCII
//!    case-insensitive, no subdomains); a `when` host only while its toggle setting is on,
//!    read at the time of the call (`EPERM`); `saveTo` needs `files.plugin` (`EPERM`);
//! 3. one DNS resolution ([`Resolver`]); **every** resolved address must be public
//!    ([`addr::is_public`]; one private answer refuses the fetch, `ENET`), and hostd connects
//!    to those vetted addresses only — the name is never resolved again, so a rebinding DNS
//!    answer cannot redirect the connection;
//! 4. TLS with verification always on (system roots through `rustls-native-certs`; no roots
//!    → `ENET`), SNI and certificate name = the declared host, ALPN `http/1.1`;
//! 5. one HTTP/1.1 request ([`http1`]): `Host` = the declared host, the plugin's headers minus
//!    the dropped ones (`Host`, `Connection`, `Proxy-*`, `Cookie`, `Accept-Encoding`,
//!    `Content-Length`, `Transfer-Encoding`, `TE`, `Upgrade`, `Keep-Alive`, `User-Agent`), and
//!    the host's `User-Agent: Bathysphere/<version> (<plugin id>)`, `Accept-Encoding: gzip, br`,
//!    `Content-Length` and `Connection: close`; no cookie jar;
//! 6. no redirect is followed: a 3xx is returned to the plugin with its `location`;
//! 7. the body is decoded (gzip, br) before the limit applies (5 MiB, 50 MiB with `saveTo`), streamed through the cap
//!    (`EQUOTA`, nothing returned or saved); everything within the timeout (default 15 s, at
//!    most 30 s, `ETIMEDOUT`); DNS, connect, TLS and protocol failures are `ENET`;
//! 8. inline when the encoded body (UTF-8 text, else base64) is ≤ 768 KiB (`EQUOTA`
//!    otherwise); with `saveTo` the body of any status streams to a temp file in `files/` that
//!    becomes the target on success, within the 50 MiB quota (`fs::SaveFile`).
//!
//! Result headers: lowercase names, repeated headers joined with `", "`, `set-cookie` removed;
//! after decoding, `content-encoding` and `content-length` are removed. At most 8 fetches are
//! in flight per plugin (the dispatcher's in-flight limit).
//!
//! Tests point [`EgressConfig::for_tests`] at a local TLS server: a [`StaticResolver`], a test
//! CA, the server's port, and an explicit list of non-public addresses that may be used (the
//! public-address rule stays on for every other address).

pub mod addr;
pub mod decode;
pub mod http1;

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use base64::Engine as _;
use serde_json::Value;
use tokio::time::Instant;

use bathys_proto::rpc::broker::{self as b, limits, methods, BrokerMethod, Encoding, FetchResponse, Saved};
use bathys_proto::rpc::MAX_INLINE_PAYLOAD_BYTES;

use super::{blocking, Shared};
use crate::types::{rpc_err, CallCtx, ErrorCode, Permission, RpcError, RpcResult};

/// Resolves host names for egress.
#[async_trait]
pub trait Resolver: Send + Sync + fmt::Debug {
    /// The addresses of `host` (every one of them is checked).
    async fn resolve(&self, host: &str) -> std::io::Result<Vec<IpAddr>>;
}

/// The system resolver (`getaddrinfo` on tokio's blocking pool).
#[derive(Debug, Default)]
pub struct SystemResolver;

#[async_trait]
impl Resolver for SystemResolver {
    async fn resolve(&self, host: &str) -> std::io::Result<Vec<IpAddr>> {
        let mut out: Vec<IpAddr> = Vec::new();
        for a in tokio::net::lookup_host((host, 443)).await? {
            if !out.contains(&a.ip()) {
                out.push(a.ip());
            }
        }
        Ok(out)
    }
}

/// A resolver with fixed answers (tests). Each name has a sequence of answers; every lookup
/// takes the next one and the last repeats (a rebinding DNS server, for example). Unknown
/// names fail.
#[derive(Debug, Default)]
pub struct StaticResolver {
    answers: Mutex<HashMap<String, Answers>>,
}

/// The answers for one name and how many lookups took one.
type Answers = (Vec<Vec<IpAddr>>, usize);

impl StaticResolver {
    /// `host` always resolves to `ips`.
    pub fn set(&self, host: &str, ips: Vec<IpAddr>) {
        self.set_sequence(host, vec![ips]);
    }

    /// `host` resolves to each answer in turn, then keeps the last.
    pub fn set_sequence(&self, host: &str, answers: Vec<Vec<IpAddr>>) {
        self.answers.lock().unwrap_or_else(|p| p.into_inner()).insert(host.to_owned(), (answers, 0));
    }

    /// How many times `host` was looked up.
    pub fn lookups(&self, host: &str) -> usize {
        self.answers.lock().unwrap_or_else(|p| p.into_inner()).get(host).map_or(0, |(_, n)| *n)
    }
}

#[async_trait]
impl Resolver for StaticResolver {
    async fn resolve(&self, host: &str) -> std::io::Result<Vec<IpAddr>> {
        let mut m = self.answers.lock().unwrap_or_else(|p| p.into_inner());
        let Some((answers, n)) = m.get_mut(host) else {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no such host"));
        };
        let a = answers.get(*n).or_else(|| answers.last()).cloned().unwrap_or_default();
        *n += 1;
        Ok(a)
    }
}

/// Which certificates TLS trusts.
#[derive(Clone)]
pub enum TlsRoots {
    /// The system store (`rustls-native-certs`, which honours `SSL_CERT_FILE`/`SSL_CERT_DIR`).
    System,
    /// Exactly these roots (tests; empty = nothing verifies).
    Store(Arc<rustls::RootCertStore>),
}

impl fmt::Debug for TlsRoots {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TlsRoots::System => f.write_str("TlsRoots::System"),
            TlsRoots::Store(s) => write!(f, "TlsRoots::Store({} roots)", s.len()),
        }
    }
}

/// Egress settings.
#[derive(Debug, Clone)]
pub struct EgressConfig {
    /// DNS.
    pub resolver: Arc<dyn Resolver>,
    /// TLS trust.
    pub roots: TlsRoots,
    /// The TCP port connected to (443; tests use their server's port while URLs stay on 443).
    pub port: u16,
    /// Non-public addresses that may be connected to anyway: empty in production (tests list
    /// their loopback server here; the rule stays on for every other address).
    pub allowed_non_public: Vec<IpAddr>,
}

impl EgressConfig {
    /// System DNS and roots, port 443, the public-address rule without exceptions.
    pub fn production() -> EgressConfig {
        EgressConfig {
            resolver: Arc::new(SystemResolver),
            roots: TlsRoots::System,
            port: 443,
            allowed_non_public: Vec::new(),
        }
    }

    /// No network: every name fails to resolve and nothing verifies.
    pub fn offline() -> EgressConfig {
        EgressConfig {
            resolver: Arc::new(StaticResolver::default()),
            roots: TlsRoots::Store(Arc::new(rustls::RootCertStore::empty())),
            port: 443,
            allowed_non_public: Vec::new(),
        }
    }

    /// A local test server: `resolver` answers, `ca` (DER) is the only root, connections go to
    /// `port`, and `allowed` non-public addresses (the server's loopback address) may be used.
    pub fn for_tests(
        resolver: Arc<dyn Resolver>,
        ca: Vec<rustls::pki_types::CertificateDer<'static>>,
        port: u16,
        allowed: Vec<IpAddr>,
    ) -> EgressConfig {
        let mut store = rustls::RootCertStore::empty();
        let (added, _) = store.add_parsable_certificates(ca);
        assert!(added > 0, "the test CA must parse");
        EgressConfig { resolver, roots: TlsRoots::Store(Arc::new(store)), port, allowed_non_public: allowed }
    }
}

/// One egress request.
#[derive(Debug, Clone)]
pub struct EgressRequest<'a> {
    /// The declared, lowercased host (DNS, SNI, certificate name and `Host`).
    pub host: &'a str,
    /// The request target (`/path?query`, no fragment).
    pub target: &'a str,
    /// The method.
    pub method: &'a str,
    /// Extra request headers (already filtered and valid).
    pub headers: &'a [(String, String)],
    /// The request body.
    pub body: &'a [u8],
    /// `User-Agent`.
    pub user_agent: &'a str,
    /// Everything must finish by then (`ETIMEDOUT`).
    pub deadline: Instant,
    /// The decoded body limit (`EQUOTA`).
    pub max_body: u64,
}

/// The response head of an egress request (the body went to the sink).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgressResponse {
    /// Status.
    pub status: u16,
    /// Headers in order, names lowercased, values as text (invalid UTF-8 replaced);
    /// `content-encoding` and `content-length` removed when the body was decoded.
    pub headers: Vec<(String, String)>,
    /// Decoded body bytes delivered to the sink.
    pub body_len: u64,
}

/// The egress client.
pub struct Egress {
    cfg: EgressConfig,
    tls: OnceLock<Result<Arc<rustls::ClientConfig>, String>>,
}

impl fmt::Debug for Egress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Egress").field("cfg", &self.cfg).finish_non_exhaustive()
    }
}

fn enet(msg: &str) -> RpcError {
    rpc_err(ErrorCode::Enet, msg)
}

fn map_http(e: http1::HttpError, max_body: u64) -> RpcError {
    match e {
        http1::HttpError::Io(_) => enet("the connection failed"),
        http1::HttpError::Malformed(m) => enet(&format!("invalid HTTP response: {m}")),
        http1::HttpError::TooLarge => {
            rpc_err(ErrorCode::Equota, format!("the response body is over {} MiB", max_body / (1024 * 1024)))
        }
        http1::HttpError::Sink(e) => e,
    }
}

impl Egress {
    /// A client for `cfg` (TLS settings are built on first use).
    pub fn new(cfg: EgressConfig) -> Egress {
        Egress { cfg, tls: OnceLock::new() }
    }

    fn tls(&self) -> RpcResult<Arc<rustls::ClientConfig>> {
        let built = self.tls.get_or_init(|| {
            let roots = match &self.cfg.roots {
                TlsRoots::Store(s) => s.clone(),
                TlsRoots::System => {
                    let found = rustls_native_certs::load_native_certs();
                    let mut store = rustls::RootCertStore::empty();
                    let (added, _) = store.add_parsable_certificates(found.certs);
                    if added == 0 {
                        tracing::error!(
                            errors = found.errors.len(),
                            "no system TLS root certificates; net.fetch is off"
                        );
                        return Err("no system root certificates".to_owned());
                    }
                    Arc::new(store)
                }
            };
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let mut c = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|e| e.to_string())?
                .with_root_certificates(roots)
                .with_no_client_auth();
            c.alpn_protocols = vec![b"http/1.1".to_vec()];
            Ok(Arc::new(c))
        });
        built.clone().map_err(|_| enet("no trusted TLS root certificates on this device"))
    }

    /// The vetted addresses of `host`: one lookup, every answer public (or explicitly allowed).
    async fn vetted(&self, host: &str) -> RpcResult<Vec<IpAddr>> {
        let ips = self.cfg.resolver.resolve(host).await.map_err(|_| enet("the host name could not be resolved"))?;
        if ips.is_empty() {
            return Err(enet("the host name could not be resolved"));
        }
        for ip in &ips {
            if !addr::is_public(*ip) && !self.cfg.allowed_non_public.contains(ip) {
                return Err(enet("the host resolves to an address that is not public"));
            }
        }
        Ok(ips)
    }

    /// Fetch: resolve and vet once, connect to a vetted address, TLS for the declared name, one
    /// request, the decoded body to `sink` (bounded by `max_body`). The whole exchange ends by
    /// the deadline.
    pub async fn fetch(
        &self,
        req: &EgressRequest<'_>,
        sink: &mut (dyn FnMut(&[u8]) -> RpcResult<()> + Send),
    ) -> RpcResult<EgressResponse> {
        match tokio::time::timeout_at(req.deadline, self.exchange(req, sink)).await {
            Ok(r) => r,
            Err(_) => Err(rpc_err(ErrorCode::Etimedout, "no response within the timeout")),
        }
    }

    async fn exchange(
        &self,
        req: &EgressRequest<'_>,
        sink: &mut (dyn FnMut(&[u8]) -> RpcResult<()> + Send),
    ) -> RpcResult<EgressResponse> {
        let tls = self.tls()?;
        let name = rustls::pki_types::ServerName::try_from(req.host.to_owned())
            .map_err(|_| rpc_err(ErrorCode::Einval, "the host is not a DNS name"))?;
        let ips = self.vetted(req.host).await?;
        let mut tcp = None;
        for ip in ips {
            if let Ok(s) = tokio::net::TcpStream::connect(SocketAddr::new(ip, self.cfg.port)).await {
                tcp = Some(s);
                break;
            }
        }
        let tcp = tcp.ok_or_else(|| enet("could not connect to the host"))?;
        let _ = tcp.set_nodelay(true);
        let mut stream = tokio_rustls::TlsConnector::from(tls)
            .connect(name, tcp)
            .await
            .map_err(|_| enet("the TLS handshake failed (certificate not trusted or not for this host)"))?;

        let mut headers: Vec<(String, String)> = vec![
            ("Host".into(), req.host.to_owned()),
            ("User-Agent".into(), req.user_agent.to_owned()),
            ("Accept-Encoding".into(), "gzip, br".into()),
            ("Connection".into(), "close".into()),
        ];
        if !req.body.is_empty() || matches!(req.method, "POST" | "PUT" | "PATCH") {
            headers.push(("Content-Length".into(), req.body.len().to_string()));
        }
        headers.extend(req.headers.iter().cloned());
        http1::write_request(&mut stream, req.method, req.target, &headers, req.body)
            .await
            .map_err(|_| enet("the connection failed while sending the request"))?;

        let mut reader = http1::Reader::new(stream);
        let head = reader.read_head().await.map_err(|e| map_http(e, req.max_body))?;
        let framing = http1::framing(&head, req.method).map_err(|e| map_http(e, req.max_body))?;
        let codings: Vec<String> = head
            .headers
            .iter()
            .filter(|(n, _)| n == "content-encoding")
            .map(|(_, v)| String::from_utf8_lossy(v).into_owned())
            .collect();
        let mut decoder = decode::Decoder::new(&codings, req.max_body);
        let mut body_len = 0u64;
        {
            let mut counted = |c: &[u8]| -> RpcResult<()> {
                body_len += c.len() as u64;
                sink(c)
            };
            let mut raw = |c: &[u8]| decoder.write(c, &mut counted);
            reader
                .read_body(framing, req.max_body.saturating_mul(2), &mut raw)
                .await
                .map_err(|e| map_http(e, req.max_body))?;
        }
        let mut counted = |c: &[u8]| -> RpcResult<()> {
            body_len += c.len() as u64;
            sink(c)
        };
        decoder.finish(&mut counted)?;
        let decoded = decoder.decodes;
        let headers = head
            .headers
            .into_iter()
            .filter(|(n, _)| !(decoded && (n == "content-encoding" || n == "content-length")))
            .map(|(n, v)| (n, String::from_utf8_lossy(&v).into_owned()))
            .collect();
        Ok(EgressResponse { status: head.status, headers, body_len })
    }
}

/// The `net.fetch` result headers: lowercase names, repeated headers joined with `", "`, no
/// `set-cookie`.
pub fn result_headers(headers: &[(String, String)]) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for (n, v) in headers {
        if n == "set-cookie" || n == "set-cookie2" {
            continue;
        }
        out.entry(n.clone())
            .and_modify(|cur| {
                cur.push_str(", ");
                cur.push_str(v);
            })
            .or_insert_with(|| v.clone());
    }
    out
}

/// The request target of a validated fetch URL: path and query, no fragment, `/` when empty.
pub fn request_target(url: &str) -> RpcResult<String> {
    let u = bathys_proto::rules::parse_web_url(url, bathys_proto::rules::MAX_WEB_URL_BYTES)
        .map_err(|e| rpc_err(ErrorCode::Einval, format!("`url`: {e}")))?;
    let tail = u.tail.split('#').next().unwrap_or("");
    Ok(match tail.as_bytes().first() {
        None => "/".to_owned(),
        Some(b'/') => tail.to_owned(),
        Some(_) => format!("/{tail}"),
    })
}

/// `User-Agent` for a plugin (§5.4).
pub fn user_agent(plugin: &str) -> String {
    format!("Bathysphere/{} ({plugin})", env!("CARGO_PKG_VERSION"))
}

/// Serve one of this file's methods; `p` is already normalized and authorized.
pub(super) async fn handle(sh: &Arc<Shared>, call: &CallCtx, method: &str, p: Value) -> RpcResult<Value> {
    if method != methods::NetFetch::NAME {
        return Err(rpc_err(ErrorCode::Einval, format!("unknown method `{method}`")));
    }
    let p = b::parse_params::<methods::NetFetch>(&p)?;
    let plugin = &call.plugin;
    let settings = sh.ctx.plugin_settings(&plugin.manifest);
    let host = b::check_fetch_target(&plugin.manifest, &settings, &p.url)?;
    if p.save_to.is_some() && !plugin.has(Permission::FilesPlugin) {
        return Err(rpc_err(ErrorCode::Eperm, "`saveTo` needs permission `files.plugin`"));
    }
    let target = request_target(&p.url)?;
    let fetch_method = p.method.clone().unwrap_or_else(|| "GET".to_owned());
    let headers: Vec<(String, String)> = p
        .headers
        .iter()
        .flatten()
        .filter(|(k, _)| !b::header_dropped(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let body = match &p.body {
        Some(s) => super::fs::decode(s, p.body_encoding.unwrap_or_default())?,
        None => Vec::new(),
    };
    let ua = user_agent(plugin.id.as_str());
    let timeout = std::time::Duration::from_millis(u64::from(p.timeout_ms.unwrap_or(limits::FETCH_DEFAULT_TIMEOUT_MS)));
    let req = EgressRequest {
        host: &host,
        target: &target,
        method: &fetch_method,
        headers: &headers,
        body: &body,
        user_agent: &ua,
        deadline: Instant::now() + timeout,
        max_body: if p.save_to.is_some() { limits::FETCH_SAVED_MAX_BYTES } else { limits::FETCH_RESPONSE_MAX_BYTES }
            as u64,
    };
    let result = match &p.save_to {
        Some(rel) => {
            let (sh2, id, rel2) = (sh.clone(), plugin.id.clone(), rel.clone());
            let mut file = blocking(move || super::fs::SaveFile::prepare(&sh2, &id, &rel2)).await?;
            let resp = sh.egress.fetch(&req, &mut |c: &[u8]| file.write(c)).await?;
            let (sh2, id) = (sh.clone(), plugin.id.clone());
            let size = blocking(move || file.commit(&sh2, &id)).await?;
            FetchResponse {
                status: resp.status,
                headers: result_headers(&resp.headers),
                body: String::new(),
                body_encoding: Encoding::Utf8,
                saved: Some(Saved { path: rel.clone(), size }),
            }
        }
        None => {
            let mut buf: Vec<u8> = Vec::new();
            let resp = sh
                .egress
                .fetch(&req, &mut |c: &[u8]| {
                    buf.extend_from_slice(c);
                    Ok(())
                })
                .await?;
            let (body, body_encoding) = match String::from_utf8(buf) {
                Ok(s) => (s, Encoding::Utf8),
                Err(e) => (base64::engine::general_purpose::STANDARD.encode(e.into_bytes()), Encoding::Base64),
            };
            if super::fs::inline_size(&body) > MAX_INLINE_PAYLOAD_BYTES {
                return Err(rpc_err(
                    ErrorCode::Equota,
                    "the response body is over the 768 KiB inline limit; use saveTo",
                ));
            }
            FetchResponse {
                status: resp.status,
                headers: result_headers(&resp.headers),
                body,
                body_encoding,
                saved: None,
            }
        }
    };
    b::result_value::<methods::NetFetch>(&result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_and_headers() {
        assert_eq!(request_target("https://a.example.com").unwrap(), "/");
        assert_eq!(request_target("https://a.example.com/x/y?q=1#frag").unwrap(), "/x/y?q=1");
        assert_eq!(request_target("https://a.example.com?q=1").unwrap(), "/?q=1");
        assert_eq!(request_target("https://a.example.com#f").unwrap(), "/");
        let h = result_headers(&[
            ("x-a".into(), "1".into()),
            ("set-cookie".into(), "s=1".into()),
            ("x-a".into(), "2".into()),
            ("content-type".into(), "text/plain".into()),
        ]);
        assert_eq!(h.len(), 2);
        assert_eq!(h["x-a"], "1, 2");
        assert!(user_agent("io.example.x.y").starts_with("Bathysphere/"));
    }
}
