// SPDX-License-Identifier: GPL-2.0-or-later
//! M4: the web UI's TCP listener (§2, §4 "Web UI", §8.1): bound only while enabled and closed
//! within 1 s, the token file, token authentication (no cookies; the WebSocket's token in its
//! subprotocol), `Host` and `Origin` rules, the headers of every response, the web UI files and
//! the WebSocket, and the per-uid and header-time bounds on unauthenticated connections.

mod api_support;
mod harness;

use std::net::SocketAddr;
use std::os::unix::fs::MetadataExt;
use std::time::Duration;

use serde_json::json;
use tokio::net::TcpStream;

use api_support::{get, host, wait_for, ws_over, HttpResponse};
use bathys_hostd::types::{ClientKind, ErrorCode};
use harness::{assert_code, manifest, Harness};

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:; media-src";

fn token(h: &Harness) -> String {
    let t = std::fs::read_to_string(h.paths.token_path()).unwrap();
    t.trim().to_owned()
}

fn write_web(h: &Harness) {
    let web = h.paths.web_dir();
    std::fs::create_dir_all(web.join("app")).unwrap();
    std::fs::write(web.join("index.html"), b"<!doctype html><title>Bathysphere</title>").unwrap();
    std::fs::write(web.join("app/main.js"), b"console.log(1)").unwrap();
    std::fs::write(web.join("app/app.css"), b"body{}").unwrap();
}

async fn enable_web(h: &Harness) -> SocketAddr {
    let mut home = h.connect(ClientKind::Home).await;
    home.request("settings.set", json!({"key": "web.enabled", "value": true})).await.unwrap();
    let api = h.ctx().svc().api.clone();
    wait_for("the web listener", Duration::from_secs(1), || api.loopback_addr().is_some()).await;
    api.loopback_addr().unwrap()
}

fn assert_tcp_headers(r: &HttpResponse) {
    assert_eq!(r.header("cross-origin-resource-policy"), Some("same-origin"), "CORP on every TCP response: {r:?}");
    assert!(!r.names().iter().any(|n| n.starts_with("access-control-")), "no CORS headers: {r:?}");
}

#[tokio::test]
async fn token_file_is_private_and_new_each_start() {
    let h = Harness::start().await;
    let t1 = token(&h);
    assert_eq!(t1.len(), 64);
    assert!(t1.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    assert_eq!(std::fs::metadata(h.paths.token_path()).unwrap().mode() & 0o777, 0o600);
    let (_, root) = h.stop().await;
    assert!(!root.path().join("run/token").exists(), "removed at shutdown");
    let h = harness::HarnessBuilder::reuse(root).start().await;
    assert_ne!(token(&h), t1, "a new token each start");
    h.shutdown().await;
}

#[tokio::test]
async fn bound_only_while_enabled_and_closed_within_a_second() {
    let h = Harness::start().await;
    assert!(h.ctx().svc().api.loopback_addr().is_none(), "not bound by default");
    let addr = enable_web(&h).await;
    assert!(addr.ip().is_loopback());
    let tok = token(&h);
    let s = TcpStream::connect(addr).await.unwrap();
    let mut ws = ws_over(s, &host(addr), "ws", &[("Authorization", &format!("Bearer {tok}"))]).await.expect("upgrade");
    ws.hello_web().await.unwrap();

    let mut home = h.connect(ClientKind::Home).await;
    let t0 = tokio::time::Instant::now();
    home.request("settings.set", json!({"key": "web.enabled", "value": false})).await.unwrap();
    let api = h.ctx().svc().api.clone();
    wait_for("the listener to close", Duration::from_secs(1), || api.loopback_addr().is_none()).await;
    assert!(TcpStream::connect(addr).await.is_err(), "nothing listens any more");
    assert!(ws.closed_within(Duration::from_secs(1)).await, "its connections are closed too");
    assert!(t0.elapsed() < Duration::from_secs(2));
    // remote.enabled alone also binds the loopback listener.
    home.request("settings.set", json!({"key": "remote.enabled", "value": true})).await.unwrap();
    wait_for("the listener for remote", Duration::from_secs(1), || api.loopback_addr().is_some()).await;
    h.shutdown().await;
}

/// The token for the WebSocket, as a browser offers it.
fn ws_protocols(tok: &str) -> String {
    format!("bathysphere.v1, bathysphere.token.{tok}")
}

#[tokio::test]
async fn data_needs_the_token_and_no_cookie_is_ever_set() {
    let h = Harness::start().await;
    write_web(&h);
    let addr = enable_web(&h).await;
    let tok = token(&h);
    let hst = host(addr);
    let bearer = format!("Bearer {tok}");

    // No credential: the web UI's page and code are served (they hold no data); assets, media
    // and the WebSocket are 403.
    for path in ["/", "/app/main.js"] {
        let r = get(addr, path, &[("Host", &hst)]).await;
        assert_eq!(r.status, 200, "{path}");
        assert_tcp_headers(&r);
        assert!(r.header("set-cookie").is_none(), "{path}");
    }
    for path in ["/plugin-assets/io.example.a.b/assets/i.png", "/media/io.example.a.b?u=x", "/api/ws"] {
        let r = get(addr, path, &[("Host", &hst)]).await;
        assert_eq!(r.status, 403, "{path}");
        assert_tcp_headers(&r);
    }
    // Wrong tokens and other schemes are refused even where none is needed; a token in a
    // non-root query is no credential.
    assert_eq!(get(addr, "/", &[("Host", &hst), ("Authorization", "Bearer 00")]).await.status, 403);
    assert_eq!(get(addr, "/", &[("Host", &hst), ("Authorization", &format!("Basic {tok}"))]).await.status, 403);
    assert_eq!(get(addr, "/", &[("Host", &hst)]).await.status, 200);
    assert_eq!(
        get(addr, &format!("/plugin-assets/io.example.a.b/assets/i.png?token={tok}"), &[("Host", &hst)]).await.status,
        403
    );
    // A cookie is never a credential (browsers send 127.0.0.1 cookies to every port).
    let r = get(addr, "/media/io.example.a.b?u=x", &[("Host", &hst), ("Cookie", "bathys_s=anything")]).await;
    assert_eq!(r.status, 403);

    // The token on the first page load: the page and its headers, no cookie.
    let r = get(addr, &format!("/?token={tok}"), &[("Host", &hst)]).await;
    assert_eq!(r.status, 200);
    assert_tcp_headers(&r);
    assert!(r.header("content-security-policy").unwrap().starts_with(CSP), "{r:?}");
    assert!(r.header("content-security-policy").unwrap().contains("https://shared.akamai.steamstatic.com"));
    assert!(r.header("content-security-policy").unwrap().ends_with("frame-ancestors 'none'"));
    assert_eq!(r.header("referrer-policy"), Some("no-referrer"));
    assert_eq!(r.header("x-frame-options"), Some("DENY"));
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(r.header("content-type"), Some("text/html; charset=utf-8"));
    assert!(r.header("set-cookie").is_none(), "no session cookie");
    assert!(!String::from_utf8_lossy(&r.body).contains(&tok), "the token is never served");
    let r = get(addr, "/app/app.css", &[("Host", &hst), ("Authorization", &bearer)]).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.header("content-type"), Some("text/css; charset=utf-8"));
    // Unknown paths and non-GET methods.
    assert_eq!(get(addr, "/app/missing.js", &[("Host", &hst)]).await.status, 404);
    assert_eq!(get(addr, "/app/../index.html", &[("Host", &hst)]).await.status, 404);
    assert_eq!(get(addr, "/token", &[("Host", &hst), ("Authorization", &bearer)]).await.status, 404);
    // Assets and media with the bearer token: re-encoded images only, 404 when not allowed
    // (no media worker here).
    let r =
        get(addr, "/plugin-assets/io.example.a.b/assets/i.png", &[("Host", &hst), ("Authorization", &bearer)]).await;
    assert_eq!(r.status, 404);
    assert_tcp_headers(&r);
    assert_eq!(
        get(
            addr,
            "/media/io.example.a.b?u=https%3A%2F%2Fx.example%2Fa.png",
            &[("Host", &hst), ("Authorization", &bearer)]
        )
        .await
        .status,
        404
    );

    // The WebSocket: the token as a subprotocol (what a browser can send); hostd selects
    // bathysphere.v1 and never echoes the token one.
    let s = TcpStream::connect(addr).await.unwrap();
    let mut raw = s;
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let req = format!(
            "GET /api/ws HTTP/1.1\r\nHost: {hst}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Protocol: {}\r\n\r\n",
            ws_protocols(&tok)
        );
        raw.write_all(req.as_bytes()).await.unwrap();
        let mut buf = vec![0u8; 4096];
        let n = tokio::time::timeout(Duration::from_secs(5), raw.read(&mut buf)).await.unwrap().unwrap();
        let head = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
        assert!(head.starts_with("http/1.1 101"), "{head}");
        assert!(head.contains("sec-websocket-protocol: bathysphere.v1\r\n"), "{head}");
        assert!(!head.contains(&tok), "the token is not echoed: {head}");
    }
    let s = TcpStream::connect(addr).await.unwrap();
    let mut ws = ws_over(s, &hst, "ws", &[("Sec-WebSocket-Protocol", &ws_protocols(&tok))]).await.expect("upgrade");
    ws.hello_web().await.unwrap();
    ws.request("plugins.list", json!({})).await.unwrap();
    for bad in [
        format!("bathysphere.token.{tok}"),
        "bathysphere.v1, bathysphere.token.00".to_owned(),
        format!("bathysphere.v1, bathysphere.token.{tok}, bathysphere.token.{tok}"),
    ] {
        let s = TcpStream::connect(addr).await.unwrap();
        assert_eq!(ws_over(s, &hst, "ws", &[("Sec-WebSocket-Protocol", &bad)]).await.err(), Some(403), "{bad}");
    }
    let s = TcpStream::connect(addr).await.unwrap();
    assert_eq!(ws_over(s, &hst, "ws", &[("Cookie", "bathys_s=x")]).await.err(), Some(403), "a cookie opens nothing");
    h.shutdown().await;
}

/// HOSTD-TCP-RESOURCE-BOUNDS: one peer uid holds at most 8 connections that have not made an
/// authenticated request (the 9th is closed at accept), an authenticated request frees its
/// connection's place, and a connection that sends no request headers within 5 s is closed.
#[tokio::test]
async fn unauthenticated_connections_are_bounded_per_uid_and_must_send_headers_in_time() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let h = Harness::start().await;
    write_web(&h);
    let addr = enable_web(&h).await;
    let hst = host(addr);
    let bearer = format!("Bearer {}", token(&h));
    // Closed by hostd within `within` (anything still unread is drained first).
    let closed = |mut s: TcpStream, within: Duration| async move {
        let mut b = [0u8; 4096];
        let deadline = tokio::time::Instant::now() + within;
        loop {
            match tokio::time::timeout_at(deadline, s.read(&mut b)).await {
                Ok(Ok(0) | Err(_)) => return true,
                Ok(Ok(_)) => {}
                Err(_) => return false,
            }
        }
    };
    let mut idle = Vec::new();
    for _ in 0..bathys_hostd::api::tcp::MAX_UNAUTHENTICATED_PER_PEER {
        idle.push(TcpStream::connect(addr).await.unwrap());
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let ninth = TcpStream::connect(addr).await.unwrap();
    assert!(closed(ninth, Duration::from_secs(2)).await, "the 9th unauthenticated connection is closed");
    // An authenticated request frees one place.
    let mut a = idle.pop().unwrap();
    let req = format!("GET /app/main.js HTTP/1.1\r\nHost: {hst}\r\nAuthorization: {bearer}\r\n\r\n");
    a.write_all(req.as_bytes()).await.unwrap();
    let mut buf = vec![0u8; 1024];
    let n = a.read(&mut buf).await.unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200"));
    let r = get(addr, "/", &[("Host", &hst)]).await;
    assert_eq!(r.status, 200, "room for one more");
    // The idle ones are closed after the 5 s header timeout (the kept-alive one too).
    let t0 = std::time::Instant::now();
    assert!(closed(idle.pop().unwrap(), Duration::from_secs(8)).await, "no headers in 5 s: closed");
    assert!(t0.elapsed() <= Duration::from_secs(6), "{:?}", t0.elapsed());
    assert!(closed(a, Duration::from_secs(8)).await, "an idle kept-alive connection is closed too");
    drop(idle);
    h.shutdown().await;
}

#[tokio::test]
async fn host_and_origin_rules() {
    let h = Harness::start().await;
    write_web(&h);
    let addr = enable_web(&h).await;
    let bearer = format!("Bearer {}", token(&h));
    let hst = host(addr);
    let ok_origin = format!("http://{hst}");
    let cases: &[(Option<&str>, Option<&str>, u16)] = &[
        (Some(&hst), None, 200),
        (Some(&hst), Some(&ok_origin), 200),
        (Some("localhost"), None, 403),
        (Some(&format!("localhost:{}", addr.port())), None, 403),
        (Some("evil.example"), None, 403),
        (None, None, 403),
        (Some(&hst), Some("https://steamloopback.host"), 403),
        (Some(&hst), Some("http://evil.example"), 403),
        (Some(&hst), Some(&format!("https://{hst}")), 403),
        (Some(&hst), Some("null"), 403),
    ];
    for (hh, origin, want) in cases {
        let mut headers = vec![("Authorization", bearer.as_str())];
        if let Some(x) = hh {
            headers.push(("Host", x));
        }
        if let Some(o) = origin {
            headers.push(("Origin", o));
        }
        let r = get(addr, "/app/main.js", &headers).await;
        assert_eq!(r.status, *want, "Host {hh:?} Origin {origin:?}");
        assert_tcp_headers(&r);
    }
    // The WebSocket follows the same rules (a page on another origin cannot open it).
    let s = TcpStream::connect(addr).await.unwrap();
    assert_eq!(
        ws_over(s, &hst, "ws", &[("Authorization", &bearer), ("Origin", "https://steamloopback.host")]).await.err(),
        Some(403)
    );
    let s = TcpStream::connect(addr).await.unwrap();
    assert_eq!(ws_over(s, &hst, "ws", &[]).await.err(), Some(403), "no credential");
    h.shutdown().await;
}

#[tokio::test]
async fn web_ui_websocket_is_never_trusted() {
    let h = Harness::start().await;
    write_web(&h);
    let addr = enable_web(&h).await;
    let tok = token(&h);
    let hst = host(addr);
    let s = TcpStream::connect(addr).await.unwrap();
    let mut ws = ws_over(
        s,
        &hst,
        "ws",
        &[("Sec-WebSocket-Protocol", &ws_protocols(&tok)), ("Origin", &format!("http://{hst}"))],
    )
    .await
    .expect("upgrade");
    assert_code(ws.request("plugins.list", json!({})).await, ErrorCode::Eperm);
    // Even claiming to be Home, a TCP client is not trusted.
    let hello = ws.request("hello", json!({"client": "home", "version": "x"})).await.unwrap();
    assert_eq!(hello["trusted"], json!(false));
    assert_code(ws.request("consent.pending", json!({})).await, ErrorCode::Eperm);
    assert_code(
        ws.request("consent.answer", json!({"consentId": "0".repeat(32), "accept": true})).await,
        ErrorCode::Eperm,
    );
    assert_code(ws.request("settings.set", json!({"key": "developerMode", "value": true})).await, ErrorCode::Eperm);
    ws.request("plugins.list", json!({})).await.unwrap();

    // A consent request started on the device is not pushed to the web UI and cannot be
    // answered from it.
    let mut home = h.connect(ClientKind::Home).await;
    home.request("settings.set", json!({"key": "developerMode", "value": true})).await.unwrap();
    let dir = h.write_plugin("webc", &manifest("io.example.tcp.webc", json!({})), "export {}", &[]);
    let v = home.request("install.start", json!({"source": "file", "path": dir})).await.unwrap();
    assert!(ws.push_named("consent.request", Duration::from_millis(300)).await.is_none());
    assert_code(
        ws.request("consent.answer", json!({"consentId": v["consentId"], "accept": true})).await,
        ErrorCode::Eperm,
    );
    assert_eq!(home.request("consent.pending", json!({})).await.unwrap().as_array().unwrap().len(), 1);
    // The old run's token is no credential.
    let (_, root) = h.stop().await;
    let h = harness::HarnessBuilder::reuse(root).start().await;
    let addr = enable_web(&h).await;
    let r = get(addr, "/", &[("Host", &host(addr)), ("Authorization", &format!("Bearer {tok}"))]).await;
    assert_eq!(r.status, 403, "the old token died with the old run");
    let s = TcpStream::connect(addr).await.unwrap();
    assert_eq!(
        ws_over(s, &host(addr), "ws", &[("Sec-WebSocket-Protocol", &ws_protocols(&tok))]).await.err(),
        Some(403)
    );
    h.shutdown().await;
}

/// Attacks on the loopback listener from a page in the user's browser (DNS rebinding, CSRF,
/// cross-site WebSocket hijacking) and from another local process without the token: spellings
/// of `Host` and `Origin` that a lenient check would accept, duplicated headers, an absolute
/// request target, encoded traversal, and the token never appearing in any answer.
#[tokio::test]
async fn rebinding_csrf_and_traversal_spellings_are_refused() {
    let h = Harness::start().await;
    write_web(&h);
    let addr = enable_web(&h).await;
    let tok = token(&h);
    let bearer = format!("Bearer {tok}");
    let hst = host(addr);
    let port = addr.port();
    let protocols = ws_protocols(&tok);
    let bad_hosts = [
        format!("127.0.0.1.:{port}"),
        format!("127.0.0.1:{port}."),
        format!("127.0.0.1:{port}.evil.example"),
        format!("[::ffff:127.0.0.1]:{port}"),
        format!("[::1]:{port}"),
        format!("0x7f000001:{port}"),
        format!("2130706433:{port}"),
        format!("127.1:{port}"),
        format!("127.0.0.1:0{port}"),
        format!("rebind.evil.example:{port}"),
        "127.0.0.1".to_owned(),
        String::new(),
    ];
    for bad in &bad_hosts {
        for cred in [vec![("Authorization", bearer.as_str())], vec![]] {
            let mut headers = vec![("Host", bad.as_str())];
            headers.extend(cred);
            let r = get(addr, "/app/main.js", &headers).await;
            assert_eq!(r.status, 403, "Host {bad:?} with {headers:?}");
        }
    }
    let bad_origins = [
        format!("http://127.0.0.1:{port}.evil.example"),
        format!("http://127.0.0.1:{port}/"),
        format!("HTTP://127.0.0.1:{port}"),
        format!("http://localhost:{port}"),
        format!("http://[::1]:{port}"),
        format!("http://127.0.0.1:{port}@evil.example"),
        "http://127.0.0.1".to_owned(),
        "file://".to_owned(),
        "null".to_owned(),
        String::new(),
    ];
    for o in &bad_origins {
        let r = get(addr, "/app/main.js", &[("Host", &hst), ("Authorization", &bearer), ("Origin", o)]).await;
        assert_eq!(r.status, 403, "Origin {o:?}");
        // Cross-site WebSocket hijacking, even with the token.
        let s = TcpStream::connect(addr).await.unwrap();
        let headers = [("Sec-WebSocket-Protocol", protocols.as_str()), ("Origin", o.as_str())];
        assert_eq!(ws_over(s, &hst, "ws", &headers).await.err(), Some(403), "{o:?}");
    }
    // Two Host or two Origin headers, one of them right: refused.
    let ok_origin = format!("http://{hst}");
    for headers in [
        vec![("Host", hst.as_str()), ("Host", "evil.example"), ("Authorization", bearer.as_str())],
        vec![("Host", "evil.example"), ("Host", hst.as_str()), ("Authorization", bearer.as_str())],
        vec![
            ("Host", hst.as_str()),
            ("Origin", ok_origin.as_str()),
            ("Origin", "http://evil.example"),
            ("Authorization", bearer.as_str()),
        ],
        vec![("Host", hst.as_str()), ("Authorization", bearer.as_str()), ("Authorization", "Bearer 00")],
    ] {
        assert_eq!(get(addr, "/app/main.js", &headers).await.status, 403, "{headers:?}");
    }
    // A wrong bearer next to a right subprotocol token is a refusal, not a fallback.
    let s = TcpStream::connect(addr).await.unwrap();
    let headers = [("Sec-WebSocket-Protocol", protocols.as_str()), ("Authorization", "Bearer 00")];
    assert_eq!(ws_over(s, &hst, "ws", &headers).await.err(), Some(403));
    // An absolute request target naming another host does not change the Host rule.
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = TcpStream::connect(addr).await.unwrap();
        let req = format!("GET http://evil.example/app/main.js HTTP/1.1\r\nHost: evil.example\r\nAuthorization: {bearer}\r\nConnection: close\r\n\r\n");
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut raw)).await;
        assert_eq!(api_support::parse_response(&raw).status, 403);
    }
    // Encoded and literal traversal never leaves the web UI, assets or media.
    for path in [
        "/app/%2e%2e/index.html",
        "/app/..%2findex.html",
        "/app/%2E%2E%2F%2E%2E%2Fstate%2Fstate.json",
        "/app/./main.js",
        "/app//main.js",
        "/app/main.js/",
        "/app/.hidden.js",
        "/plugin-assets/io.example.a.b/assets/%2e%2e/manifest.json",
        "/plugin-assets/io.example.a.b/../../state/state.json",
        "/plugin-assets/../token",
        "/media/io.example.a.b?u=file%3A%2F%2F%2Fetc%2Fpasswd",
        "/media/io.example.a.b?u=asset%3A..%2Fmain.js",
        "/media/..%2f..%2frun%2ftoken?u=x",
        "/run/token",
        "/state/state.json",
    ] {
        let r = get(addr, path, &[("Host", &hst), ("Authorization", &bearer)]).await;
        assert!(r.status == 404 || r.status == 400, "{path}: {}", r.status);
        assert!(!String::from_utf8_lossy(&r.body).contains(&tok), "{path}");
        assert!(!r.headers.iter().any(|(_, v)| v.contains(&tok)), "{path}");
    }
    h.shutdown().await;
}
