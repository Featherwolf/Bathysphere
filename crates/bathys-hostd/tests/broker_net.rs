// SPDX-License-Identifier: GPL-2.0-or-later
//! `net.fetch` egress (§5.4) against a local TLS server signed by a per-test CA: the public-IP
//! rule (every resolved address), DNS rebinding, redirects, size and inline limits, gzip bombs,
//! timeouts, TLS name and trust failures, header rules, `when` hosts, `saveTo` and the
//! in-flight limit.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use bathys_hostd::broker::net::{EgressConfig, StaticResolver};
use bathys_hostd::broker::{self, BrokerConfig};
use bathys_hostd::types::{CallCtx, ErrorCode, Manifest, PackageSource, Permission, PluginCtx, RunId};
use bathys_hostd::{testing, HostCtx};

const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// What the server saw.
#[derive(Debug, Clone)]
struct Seen {
    sni: Option<String>,
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Seen {
    fn header(&self, name: &str) -> Vec<String> {
        self.headers.iter().filter(|(n, _)| n == name).map(|(_, v)| v.clone()).collect()
    }
}

/// One scripted reply.
struct Reply {
    delay: Duration,
    bytes: Vec<u8>,
}

fn reply(bytes: impl Into<Vec<u8>>) -> Reply {
    Reply { delay: Duration::ZERO, bytes: bytes.into() }
}

fn ok(body: &str, extra: &str) -> Reply {
    reply(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{extra}\r\n{body}", body.len()))
}

type Handler = Arc<dyn Fn(&Seen) -> Reply + Send + Sync>;

#[derive(Debug)]
struct BySni {
    good: Arc<rustls::sign::CertifiedKey>,
    untrusted: Arc<rustls::sign::CertifiedKey>,
}

impl rustls::server::ResolvesServerCert for BySni {
    fn resolve(&self, hello: rustls::server::ClientHello<'_>) -> Option<Arc<rustls::sign::CertifiedKey>> {
        Some(if hello.server_name() == Some("untrusted.example.com") {
            self.untrusted.clone()
        } else {
            self.good.clone()
        })
    }
}

struct Pki {
    ca_der: rustls::pki_types::CertificateDer<'static>,
    server: Arc<rustls::ServerConfig>,
}

fn certified(
    names: &[&str],
    issuer: &rcgen::Certificate,
    issuer_key: &rcgen::KeyPair,
) -> Arc<rustls::sign::CertifiedKey> {
    let key = rcgen::KeyPair::generate().unwrap();
    let params = rcgen::CertificateParams::new(names.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap();
    let cert = params.signed_by(&key, issuer, issuer_key).unwrap();
    let der = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
    Arc::new(
        rustls::sign::CertifiedKey::from_der(vec![cert.der().clone()], der, &rustls::crypto::ring::default_provider())
            .unwrap(),
    )
}

fn ca(name: &str) -> (rcgen::Certificate, rcgen::KeyPair) {
    let key = rcgen::KeyPair::generate().unwrap();
    let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    p.distinguished_name.push(rcgen::DnType::CommonName, name);
    (p.self_signed(&key).unwrap(), key)
}

fn pki() -> Pki {
    let (ca_cert, ca_key) = ca("Bathysphere test CA");
    let (other_ca, other_key) = ca("Someone else's CA");
    let good = certified(
        &["api.example.com", "sync.example.com", "rebind.example.com", "media.example.com"],
        &ca_cert,
        &ca_key,
    );
    let untrusted = certified(&["untrusted.example.com"], &other_ca, &other_key);
    let mut server = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(BySni { good, untrusted }));
    server.alpn_protocols = vec![b"http/1.1".to_vec()];
    Pki { ca_der: ca_cert.der().clone(), server: Arc::new(server) }
}

struct Server {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Server {
    fn hits(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

async fn read_request<S: tokio::io::AsyncRead + Unpin>(
    s: &mut S,
) -> Option<(String, String, Vec<(String, String)>, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        let n = s.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target) = (first.next()?.to_owned(), first.next()?.to_owned());
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let len: usize = headers.iter().find(|(k, _)| k == "content-length").and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
    let mut body = buf[end + 4..].to_vec();
    while body.len() < len {
        let n = s.read(&mut tmp).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    Some((method, target, headers, body))
}

async fn serve(pki: &Pki, handler: Handler) -> Server {
    let listener = TcpListener::bind(SocketAddr::new(LOCAL, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let acceptor = tokio_rustls::TlsAcceptor::from(pki.server.clone());
    let seen2 = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else { return };
            let acceptor = acceptor.clone();
            let handler = handler.clone();
            let seen = seen2.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else { return };
                let sni = tls.get_ref().1.server_name().map(str::to_owned);
                let Some((method, target, headers, body)) = read_request(&mut tls).await else { return };
                let s = Seen { sni, method, target, headers, body };
                seen.lock().unwrap().push(s.clone());
                let r = handler(&s);
                tokio::time::sleep(r.delay).await;
                let _ = tls.write_all(&r.bytes).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    Server { port, seen }
}

const MANIFEST: &str = r#"{"manifestVersion":1,"id":"io.example.net.test","name":"Net","version":"1.0.0",
    "description":"d","api":"^1.1","permissions":["network","files.plugin"],
    "network":["api.example.com","rebind.example.com","evil.example.com","mixed.example.com",
               "untrusted.example.com","wrongname.example.com","loop.example.com",
               {"host":"sync.example.com","reason":"Sync","when":"sync"}],
    "settings":[{"key":"sync","type":"toggle","label":"Sync","default":false}]}"#;

struct Env {
    _dir: tempfile::TempDir,
    ctx: HostCtx,
    resolver: Arc<StaticResolver>,
    call: CallCtx,
    plain: CallCtx,
}

fn env(pki: &Pki, port: u16) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let resolver = Arc::new(StaticResolver::default());
    for h in ["api.example.com", "sync.example.com", "untrusted.example.com", "wrongname.example.com"] {
        resolver.set(h, vec![LOCAL]);
    }
    resolver.set("evil.example.com", vec!["192.168.1.10".parse().unwrap()]);
    resolver.set("mixed.example.com", vec![LOCAL, "10.0.0.1".parse().unwrap()]);
    resolver.set("loop.example.com", vec!["127.0.0.2".parse().unwrap()]);
    let egress = EgressConfig::for_tests(resolver.clone(), vec![pki.ca_der.clone()], port, vec![LOCAL]);
    let ctx = testing::ctx_with(dir.path(), move |ctx, svc| {
        let mut cfg = BrokerConfig::fake(ctx.paths());
        cfg.egress = egress;
        let parts = broker::build(ctx, cfg);
        svc.broker = parts.broker;
        svc.dialogs = parts.dialogs;
        svc.media = parts.media;
    });
    let m = Arc::new(Manifest::parse(MANIFEST).unwrap());
    let mk = |granted: &[Permission]| CallCtx {
        plugin: Arc::new(PluginCtx::new(m.clone(), granted, dir.path().join("pkg"), PackageSource::File)),
        run: RunId(1),
        call_id: 1,
    };
    let call = mk(&[Permission::Network, Permission::FilesPlugin]);
    let plain = mk(&[Permission::Network]);
    Env { _dir: dir, ctx, resolver, call, plain }
}

impl Env {
    async fn fetch(&self, p: Value) -> Result<Value, bathys_hostd::types::RpcError> {
        self.ctx.svc().broker.call(&self.call, "net.fetch", &p).await
    }
}

fn code(r: Result<Value, bathys_hostd::types::RpcError>) -> ErrorCode {
    r.expect_err("must fail").code
}

#[tokio::test]
async fn get_and_post_with_the_header_rules() {
    let pki = pki();
    let srv = serve(
        &pki,
        Arc::new(|s: &Seen| {
            if s.method == "POST" {
                ok("posted", "")
            } else {
                ok(
                    r#"{"ok":true}"#,
                    "Content-Type: application/json\r\nSet-Cookie: a=1\r\nX-Multi: a\r\nX-Multi: b\r\n",
                )
            }
        }),
    )
    .await;
    let e = env(&pki, srv.port);
    let v = e
        .fetch(json!({
            "url": "https://API.example.com:443/v1/items?x=1#frag",
            "headers": {"Authorization": "Bearer t", "Cookie": "c=1", "User-Agent": "evil", "Host": "other",
                        "Proxy-Authorization": "x", "Accept-Encoding": "identity", "X-Custom": "yes"}
        }))
        .await
        .unwrap();
    assert_eq!(v["status"], json!(200));
    assert_eq!(v["body"], json!(r#"{"ok":true}"#));
    assert_eq!(v["bodyEncoding"], json!("utf8"));
    assert_eq!(v["headers"]["content-type"], json!("application/json"));
    assert_eq!(v["headers"]["x-multi"], json!("a, b"));
    assert!(v["headers"].get("set-cookie").is_none(), "set-cookie removed");
    assert!(v.get("saved").is_none());
    let s = &srv.hits()[0];
    assert_eq!(s.sni.as_deref(), Some("api.example.com"), "SNI is the declared name");
    assert_eq!(s.method, "GET");
    assert_eq!(s.target, "/v1/items?x=1", "no fragment on the wire");
    assert_eq!(s.header("host"), vec!["api.example.com"]);
    assert_eq!(
        s.header("user-agent"),
        vec![format!("Bathysphere/{} (io.example.net.test)", env!("CARGO_PKG_VERSION"))]
    );
    assert_eq!(s.header("accept-encoding"), vec!["gzip, br"]);
    assert_eq!(s.header("authorization"), vec!["Bearer t"]);
    assert_eq!(s.header("x-custom"), vec!["yes"]);
    for dropped in ["cookie", "proxy-authorization"] {
        assert!(s.header(dropped).is_empty(), "{dropped} must be dropped");
    }
    assert!(s.header("content-length").is_empty(), "no body, no length on GET");

    let v = e
        .fetch(
            json!({"url": "https://api.example.com/up", "method": "POST", "body": "AAEC/w==", "bodyEncoding": "base64",
                      "headers": {"Content-Length": "999", "Transfer-Encoding": "chunked"}}),
        )
        .await
        .unwrap();
    assert_eq!(v["body"], json!("posted"));
    let s = &srv.hits()[1];
    assert_eq!(s.body, vec![0, 1, 2, 255]);
    assert_eq!(s.header("content-length"), vec!["4"]);
    assert!(s.header("transfer-encoding").is_empty());
}

#[tokio::test]
async fn every_resolved_address_must_be_public() {
    let pki = pki();
    let srv = serve(&pki, Arc::new(|_: &Seen| ok("x", ""))).await;
    let e = env(&pki, srv.port);
    assert_eq!(code(e.fetch(json!({"url": "https://evil.example.com/"})).await), ErrorCode::Enet);
    // One public (allowed) and one private answer: refused, nothing connected.
    assert_eq!(code(e.fetch(json!({"url": "https://mixed.example.com/"})).await), ErrorCode::Enet);
    // Loopback addresses other than the one the test allows stay refused.
    assert_eq!(code(e.fetch(json!({"url": "https://loop.example.com/"})).await), ErrorCode::Enet);
    for ip in ["169.254.169.254", "100.64.1.1", "0.0.0.0", "::1", "fd00::1", "fe80::1", "::ffff:127.0.0.1", "224.0.0.1"]
    {
        e.resolver.set("evil.example.com", vec![ip.parse().unwrap()]);
        assert_eq!(code(e.fetch(json!({"url": "https://evil.example.com/"})).await), ErrorCode::Enet, "{ip}");
    }
    assert!(srv.hits().is_empty(), "no refused fetch reached a server");
}

#[tokio::test]
async fn a_rebinding_answer_never_changes_the_connected_address() {
    let pki = pki();
    let srv = serve(&pki, Arc::new(|_: &Seen| ok("first", ""))).await;
    let e = env(&pki, srv.port);
    // First lookup: the vetted (allowed) address; any later lookup would say 10.0.0.1.
    e.resolver.set_sequence("rebind.example.com", vec![vec![LOCAL], vec!["10.0.0.1".parse().unwrap()]]);
    let v = e.fetch(json!({"url": "https://rebind.example.com/"})).await.unwrap();
    assert_eq!(v["body"], json!("first"));
    assert_eq!(e.resolver.lookups("rebind.example.com"), 1, "resolved once, connected to the vetted address");
    assert_eq!(srv.hits().len(), 1);
    // The next fetch resolves again and sees the private answer: refused.
    assert_eq!(code(e.fetch(json!({"url": "https://rebind.example.com/"})).await), ErrorCode::Enet);
    assert_eq!(srv.hits().len(), 1);
}

#[tokio::test]
async fn redirects_are_returned_not_followed() {
    let pki = pki();
    let srv = serve(
        &pki,
        Arc::new(|_: &Seen| {
            reply("HTTP/1.1 302 Found\r\nLocation: https://evil.example.com/steal\r\nContent-Length: 0\r\n\r\n")
        }),
    )
    .await;
    let e = env(&pki, srv.port);
    let v = e.fetch(json!({"url": "https://api.example.com/start"})).await.unwrap();
    assert_eq!(v["status"], json!(302));
    assert_eq!(v["headers"]["location"], json!("https://evil.example.com/steal"));
    assert_eq!(v["body"], json!(""));
    assert_eq!(srv.hits().len(), 1, "the Location was not fetched");
    assert_eq!(e.resolver.lookups("evil.example.com"), 0);
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut g = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    g.write_all(data).unwrap();
    g.finish().unwrap()
}

#[tokio::test]
async fn size_limits_apply_after_decoding() {
    let pki = pki();
    let big = vec![b'a'; 5 * 1024 * 1024 + 1];
    let bomb = gzip(&vec![0u8; 6 * 1024 * 1024]);
    let big_bomb = gzip(&vec![0u8; 50 * 1024 * 1024 + 1]);
    let small_gz = gzip(b"compressed hello");
    let inline_max = vec![b'b'; 768 * 1024 + 1];
    let srv = serve(
        &pki,
        Arc::new(move |s: &Seen| match s.target.as_str() {
            "/big" => reply(
                [format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", big.len()).into_bytes(), big.clone()]
                    .concat(),
            ),
            "/big-close" => reply([b"HTTP/1.1 200 OK\r\n\r\n".to_vec(), big.clone()].concat()),
            "/bomb" => reply(
                [
                    format!("HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n", bomb.len())
                        .into_bytes(),
                    bomb.clone(),
                ]
                .concat(),
            ),
            "/big-bomb" => reply(
                [
                    format!("HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n", big_bomb.len())
                        .into_bytes(),
                    big_bomb.clone(),
                ]
                .concat(),
            ),
            "/gz" => reply(
                [
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                        small_gz.len()
                    )
                    .into_bytes(),
                    small_gz.clone(),
                    b"\r\n0\r\n\r\n".to_vec(),
                ]
                .concat(),
            ),
            "/inline" => reply(
                [
                    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", inline_max.len()).into_bytes(),
                    inline_max.clone(),
                ]
                .concat(),
            ),
            "/binary" => reply(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n\xff\x00\xfe".to_vec()),
            _ => ok("?", ""),
        }),
    )
    .await;
    let e = env(&pki, srv.port);
    assert_eq!(code(e.fetch(json!({"url": "https://api.example.com/big"})).await), ErrorCode::Equota);
    assert_eq!(code(e.fetch(json!({"url": "https://api.example.com/big-close"})).await), ErrorCode::Equota);
    assert_eq!(code(e.fetch(json!({"url": "https://api.example.com/bomb"})).await), ErrorCode::Equota);
    let v = e.fetch(json!({"url": "https://api.example.com/gz"})).await.unwrap();
    assert_eq!(v["body"], json!("compressed hello"));
    assert!(v["headers"].get("content-encoding").is_none(), "decoded: content-encoding removed");
    assert_eq!(code(e.fetch(json!({"url": "https://api.example.com/inline"})).await), ErrorCode::Equota, "inline rule");
    let v = e.fetch(json!({"url": "https://api.example.com/binary"})).await.unwrap();
    assert_eq!((v["body"].clone(), v["bodyEncoding"].clone()), (json!("/wD+"), json!("base64")));

    // saveTo streams a body too large for inline into files/ and counts it.
    let v = e.fetch(json!({"url": "https://api.example.com/inline", "saveTo": "dl/inline.bin"})).await.unwrap();
    assert_eq!(v["saved"], json!({"path": "dl/inline.bin", "size": 768 * 1024 + 1}));
    assert_eq!(v["body"], json!(""));
    let files = e.ctx.paths().plugin_files_dir(&e.call.plugin.id);
    assert_eq!(std::fs::metadata(files.join("dl/inline.bin")).unwrap().len(), 768 * 1024 + 1);
    let part = e
        .ctx
        .svc()
        .broker
        .call(&e.call, "fs.read", &json!({"path": "dl/inline.bin", "offset": 768 * 1024, "length": 10}))
        .await
        .unwrap();
    assert_eq!(part, json!("b"));
    // A saved body may pass 5 MiB, up to 50 MiB: over it, nothing is saved and no temp file is left behind.
    let v = e.fetch(json!({"url": "https://api.example.com/big", "saveTo": "dl/big.bin"})).await.unwrap();
    assert_eq!(v["saved"], json!({"path": "dl/big.bin", "size": 5 * 1024 * 1024 + 1}));
    assert_eq!(
        code(e.fetch(json!({"url": "https://api.example.com/big-bomb", "saveTo": "dl/bomb.bin"})).await),
        ErrorCode::Equota
    );
    let mut names: Vec<String> = std::fs::read_dir(files.join("dl"))
        .unwrap()
        .map(|d| d.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, vec!["big.bin", "inline.bin"]);
    // saveTo needs files.plugin; a directory target is refused.
    let r = e
        .ctx
        .svc()
        .broker
        .call(&e.plain, "net.fetch", &json!({"url": "https://api.example.com/x", "saveTo": "y"}))
        .await;
    assert_eq!(code(r), ErrorCode::Eperm);
    assert_eq!(code(e.fetch(json!({"url": "https://api.example.com/x", "saveTo": "dl"})).await), ErrorCode::Einval);
}

#[tokio::test]
async fn saved_files_count_towards_the_files_quota() {
    let pki = pki();
    let body = vec![b'z'; 1024 * 1024];
    let srv = serve(
        &pki,
        Arc::new(move |_: &Seen| {
            reply(
                [
                    format!("HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes(),
                    body.clone(),
                ]
                .concat(),
            )
        }),
    )
    .await;
    let e = env(&pki, srv.port);
    let files = e.ctx.paths().plugin_files_dir(&e.call.plugin.id);
    e.ctx.svc().broker.call(&e.call, "fs.write", &json!({"path": "seed", "data": ""})).await.unwrap();
    std::fs::File::create(files.join("filler")).unwrap().set_len(49 * 1024 * 1024 + 512 * 1024).unwrap();
    assert_eq!(code(e.fetch(json!({"url": "https://api.example.com/f", "saveTo": "f.bin"})).await), ErrorCode::Equota);
    assert!(!files.join("f.bin").exists());
    std::fs::remove_file(files.join("filler")).unwrap();
    let v = e.fetch(json!({"url": "https://api.example.com/f", "saveTo": "f.bin"})).await.unwrap();
    assert_eq!(v["status"], json!(404), "any status is saved");
    assert_eq!(v["saved"]["size"], json!(1024 * 1024));
}

#[tokio::test]
async fn timeouts_and_tls_failures() {
    let pki = pki();
    let srv = serve(
        &pki,
        Arc::new(|s: &Seen| {
            if s.target == "/slow" {
                Reply { delay: Duration::from_secs(3), bytes: ok("late", "").bytes }
            } else {
                ok("x", "")
            }
        }),
    )
    .await;
    let e = env(&pki, srv.port);
    assert_eq!(
        code(e.fetch(json!({"url": "https://api.example.com/slow", "timeoutMs": 300})).await),
        ErrorCode::Etimedout
    );
    // A certificate from another CA, and a certificate for other names: ENET, no request sent.
    let before = srv.hits().len();
    assert_eq!(code(e.fetch(json!({"url": "https://untrusted.example.com/"})).await), ErrorCode::Enet);
    assert_eq!(code(e.fetch(json!({"url": "https://wrongname.example.com/"})).await), ErrorCode::Enet);
    assert_eq!(srv.hits().len(), before);
    // Nothing listening: ENET.
    let closed = {
        let l = std::net::TcpListener::bind((LOCAL, 0)).unwrap();
        l.local_addr().unwrap().port()
    };
    let e2 = env(&pki, closed);
    assert_eq!(code(e2.fetch(json!({"url": "https://api.example.com/"})).await), ErrorCode::Enet);
}

#[tokio::test]
async fn hosts_ports_and_when_toggles() {
    let pki = pki();
    let srv = serve(&pki, Arc::new(|_: &Seen| ok("hi", ""))).await;
    let e = env(&pki, srv.port);
    for (url, c) in [
        ("https://undeclared.example.com/", ErrorCode::Eperm),
        ("https://sub.api.example.com/", ErrorCode::Eperm),
        ("https://api.example.com:8443/", ErrorCode::Einval),
        ("http://api.example.com/", ErrorCode::Einval),
        ("https://127.0.0.1/", ErrorCode::Einval),
        ("https://user:pw@api.example.com/", ErrorCode::Einval),
        ("https://localhost/", ErrorCode::Einval),
        ("https://sync.example.com/", ErrorCode::Eperm),
    ] {
        assert_eq!(code(e.fetch(json!({"url": url})).await), c, "{url}");
    }
    for (p, c) in [
        (json!({"url": "https://api.example.com/", "method": "CONNECT"}), ErrorCode::Einval),
        (json!({"url": "https://api.example.com/", "headers": {":authority": "x"}}), ErrorCode::Einval),
        (json!({"url": "https://api.example.com/", "headers": {"X-Bad": "a\r\nInjected: 1"}}), ErrorCode::Einval),
        (json!({"url": "https://api.example.com/", "headers": {"Bad Name": "x"}}), ErrorCode::Einval),
        (json!({"url": "https://api.example.com/", "timeoutMs": 30001}), ErrorCode::Einval),
        (json!({"url": "https://api.example.com/", "body": "x".repeat(768 * 1024 + 1)}), ErrorCode::Equota),
    ] {
        assert_eq!(code(e.fetch(p.clone()).await), c, "{p}");
    }
    assert!(srv.hits().is_empty());
    // The `when` toggle turns the host on and off at call time.
    e.ctx.set_plugin_setting(&e.call.plugin.manifest, "sync", &json!(true)).unwrap();
    assert_eq!(e.fetch(json!({"url": "https://sync.example.com/"})).await.unwrap()["body"], json!("hi"));
    e.ctx.set_plugin_setting(&e.call.plugin.manifest, "sync", &json!(false)).unwrap();
    assert_eq!(code(e.fetch(json!({"url": "https://sync.example.com/"})).await), ErrorCode::Eperm);
    // Without the permission nothing is fetched.
    let none = CallCtx {
        plugin: Arc::new(PluginCtx::new(
            e.call.plugin.manifest.clone(),
            &[],
            e.call.plugin.package_dir.clone(),
            PackageSource::File,
        )),
        run: RunId(1),
        call_id: 2,
    };
    assert_eq!(
        code(e.ctx.svc().broker.call(&none, "net.fetch", &json!({"url": "https://api.example.com/"})).await),
        ErrorCode::Eperm
    );
}

#[tokio::test]
async fn at_most_eight_fetches_in_flight() {
    let pki = pki();
    let srv =
        serve(&pki, Arc::new(|_: &Seen| Reply { delay: Duration::from_millis(1500), bytes: ok("done", "").bytes }))
            .await;
    let e = Arc::new(env(&pki, srv.port));
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let e = e.clone();
        tasks.push(tokio::spawn(async move { e.fetch(json!({"url": "https://api.example.com/"})).await }));
    }
    let t0 = std::time::Instant::now();
    while srv.hits().len() < 8 {
        assert!(t0.elapsed() < Duration::from_secs(10), "the 8 fetches did not arrive");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(code(e.fetch(json!({"url": "https://api.example.com/"})).await), ErrorCode::Erate);
    let mut statuses = BTreeMap::new();
    for t in tasks {
        *statuses.entry(t.await.unwrap().unwrap()["status"].as_u64().unwrap()).or_insert(0) += 1;
    }
    assert_eq!(statuses, BTreeMap::from([(200, 8)]));
    e.fetch(json!({"url": "https://api.example.com/"})).await.unwrap();
}

/// Attack: URL tricks that try to make hostd connect somewhere else than a declared host, send a
/// `Host` or SNI the plugin chose, or smuggle a second request line. Only the ones that name a
/// declared host exactly reach the server, always with the declared host as SNI and `Host` and
/// a request target hostd re-built; `saveTo` never leaves `files/`.
#[tokio::test]
async fn url_tricks_never_reach_another_host() {
    let pki = pki();
    let srv = serve(&pki, Arc::new(|_: &Seen| ok("hi", ""))).await;
    let e = env(&pki, srv.port);
    let refused = [
        "HTTPS://api.example.com/",
        "https:api.example.com/",
        "https:/api.example.com/",
        "https:///api.example.com/",
        "https://api.example.com./",
        "https://api.example.com..",
        "https://api.example.com.evil.example.com/",
        "https://evil.example.com\\@api.example.com/",
        "https://api.example.com\\@evil.example.com/",
        "https://evil.example.com@api.example.com/",
        "https://api.example.com@evil.example.com/",
        "https://api.example.com:443@evil.example.com/",
        "https://api.example.com:0/",
        "https://api.example.com:80/",
        "https://api.example.com:65979/",
        "https://api.example.com:/",
        "https://api.example.com:4 43/",
        "https://[::1]/",
        "https://[::ffff:127.0.0.1]/",
        "https://127.1/",
        "https://2130706433/",
        "https://0x7f.0.0.1/",
        "https://api%2eexample.com/",
        "https://api.example.com%2f@evil.example.com/",
        "https://аpi.example.com/",
        "https://xn--pi-7ld.example.com/",
        "https://api.example.com/\r\nHost: evil.example.com",
        "https://api.example.com/ HTTP/1.1\r\nX: y",
        "https://api.example.com/a b",
        "https://api.example.com/\u{0}",
        "https://api.example.com/\t",
        "https://api.example.com/é",
        " https://api.example.com/",
        "https://api.example.com/ ",
    ];
    for url in refused {
        let c = code(e.fetch(json!({"url": url})).await);
        assert!(matches!(c, ErrorCode::Einval | ErrorCode::Eperm), "{url:?}: {c:?}");
    }
    assert!(srv.hits().is_empty(), "none of them connected: {:?}", srv.hits().len());

    // These name the declared host: they reach it, with hostd's SNI, Host and request target.
    for (url, target) in [
        ("https://API.Example.COM/x", "/x"),
        ("https://api.example.com:443/y?q=1#frag@evil.example.com", "/y?q=1"),
        ("https://api.example.com?@evil.example.com", "/?@evil.example.com"),
        ("https://api.example.com/@evil.example.com/../z", "/@evil.example.com/../z"),
    ] {
        e.fetch(json!({"url": url})).await.unwrap_or_else(|err| panic!("{url}: {err:?}"));
        let s = srv.hits().pop().unwrap();
        assert_eq!(s.sni.as_deref(), Some("api.example.com"), "{url}");
        assert_eq!(s.target, target, "{url}");
        let host: Vec<&str> = s.headers.iter().filter(|(k, _)| k == "host").map(|(_, v)| v.as_str()).collect();
        assert_eq!(host, ["api.example.com"], "{url}");
    }
    // A plugin-supplied Host, Connection or Transfer-Encoding is dropped, never doubled.
    e.fetch(json!({"url": "https://api.example.com/h", "method": "POST", "body": "b",
        "headers": {"host": "evil.example.com", "Transfer-Encoding": "chunked", "connection": "keep-alive",
                    "content-length": "999", "cookie": "a=b", "user-agent": "spoof"}}))
        .await
        .unwrap();
    let s = srv.hits().pop().unwrap();
    for (name, want) in [("host", "api.example.com"), ("content-length", "1"), ("connection", "close")] {
        let vals: Vec<&str> = s.headers.iter().filter(|(k, _)| k == name).map(|(_, v)| v.as_str()).collect();
        assert_eq!(vals, [want], "{name}");
    }
    assert!(!s.headers.iter().any(|(k, _)| k == "transfer-encoding" || k == "cookie"));
    assert!(s.headers.iter().any(|(k, v)| k == "user-agent" && v.starts_with("Bathysphere/")));
    assert_eq!(s.body, b"b");

    // saveTo traversal and hidden names are refused before anything is fetched.
    let before = srv.hits().len();
    for p in ["../x", "/etc/x", "a/../../x", ".bathys-tmp-x", "a/.hidden", "a//b", "", "a\\b", "./x"] {
        let c = code(e.fetch(json!({"url": "https://api.example.com/s", "saveTo": p})).await);
        assert_eq!(c, ErrorCode::Einval, "{p:?}");
    }
    assert_eq!(srv.hits().len(), before);
}
