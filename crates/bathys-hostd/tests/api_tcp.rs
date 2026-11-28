// SPDX-License-Identifier: GPL-2.0-or-later
//! M4: the web UI's TCP listener (§2, §4 "Web UI", §8.1): bound only while enabled and closed
//! within 1 s, the token file, token/cookie authentication on every request, `Host` and
//! `Origin` rules, the headers of every response, the web UI files and the WebSocket.

mod api_support;
mod harness;

use std::net::SocketAddr;
use std::os::unix::fs::MetadataExt;
use std::time::Duration;

use serde_json::json;
use tokio::net::TcpStream;

use api_support::{get, host, session_cookie, wait_for, ws_over, HttpResponse};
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

#[tokio::test]
async fn every_request_needs_the_token_or_the_cookie() {
    let h = Harness::start().await;
    write_web(&h);
    let addr = enable_web(&h).await;
    let tok = token(&h);
    let hst = host(addr);
    let bearer = format!("Bearer {tok}");

    // No credential: 403 for everything, static files included.
    for path in
        ["/", "/app/main.js", "/plugin-assets/io.example.a.b/assets/i.png", "/media/io.example.a.b?u=x", "/api/ws"]
    {
        let r = get(addr, path, &[("Host", &hst)]).await;
        assert_eq!(r.status, 403, "{path}");
        assert_tcp_headers(&r);
    }
    // Wrong tokens, other schemes, a token in a non-root query: refused.
    assert_eq!(get(addr, "/", &[("Host", &hst), ("Authorization", "Bearer 00")]).await.status, 403);
    assert_eq!(get(addr, "/", &[("Host", &hst), ("Authorization", &format!("Basic {tok}"))]).await.status, 403);
    assert_eq!(get(addr, &format!("/app/main.js?token={tok}"), &[("Host", &hst)]).await.status, 403);
    assert_eq!(get(addr, "/", &[("Host", &hst), ("Cookie", "bathys_s=forged")]).await.status, 403);

    // The token on the first page load: the page, its headers, and a session cookie.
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
    let set_cookie = r.headers.iter().find(|(k, _)| k == "set-cookie").map(|(_, v)| v.clone()).expect("cookie set");
    assert!(set_cookie.contains("HttpOnly") && set_cookie.contains("SameSite=Strict") && set_cookie.contains("Path=/"));
    assert!(!set_cookie.contains("Secure"), "Secure only on the LAN port");
    let sid = session_cookie(&r).unwrap();
    assert!(!sid.contains(&tok), "the cookie is not the token");
    assert!(!String::from_utf8_lossy(&r.body).contains(&tok), "the token is never served");

    // The cookie alone works for every later request; the token in a header too.
    let cookie = format!("bathys_s={sid}");
    let r = get(addr, "/app/main.js", &[("Host", &hst), ("Cookie", &cookie)]).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.header("content-type"), Some("text/javascript; charset=utf-8"));
    assert_eq!(r.body, b"console.log(1)");
    let r = get(addr, "/app/app.css", &[("Host", &hst), ("Authorization", &bearer)]).await;
    assert_eq!(r.status, 200);
    assert!(r.header("set-cookie").is_none(), "only `/` sets the cookie");
    // Unknown paths and non-GET methods.
    assert_eq!(get(addr, "/app/missing.js", &[("Host", &hst), ("Cookie", &cookie)]).await.status, 404);
    assert_eq!(get(addr, "/app/../index.html", &[("Host", &hst), ("Cookie", &cookie)]).await.status, 404);
    assert_eq!(get(addr, "/token", &[("Host", &hst), ("Cookie", &cookie)]).await.status, 404);
    // Assets and media: re-encoded images only, 404 when not allowed (no media worker here).
    let r = get(addr, "/plugin-assets/io.example.a.b/assets/i.png", &[("Host", &hst), ("Cookie", &cookie)]).await;
    assert_eq!(r.status, 404);
    assert_tcp_headers(&r);
    assert_eq!(
        get(addr, "/media/io.example.a.b?u=https%3A%2F%2Fx.example%2Fa.png", &[("Host", &hst), ("Cookie", &cookie)])
            .await
            .status,
        404
    );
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
    let r = get(addr, &format!("/?token={tok}"), &[("Host", &hst)]).await;
    let cookie = format!("bathys_s={}", session_cookie(&r).unwrap());
    let s = TcpStream::connect(addr).await.unwrap();
    let mut ws =
        ws_over(s, &hst, "ws", &[("Cookie", &cookie), ("Origin", &format!("http://{hst}"))]).await.expect("upgrade");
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
    // A stale cookie (another run's) is no credential.
    let (_, root) = h.stop().await;
    let h = harness::HarnessBuilder::reuse(root).start().await;
    let addr = enable_web(&h).await;
    let r = get(addr, "/app/main.js", &[("Host", &host(addr)), ("Cookie", &cookie)]).await;
    assert_eq!(r.status, 403);
    let r = get(addr, "/", &[("Host", &host(addr)), ("Authorization", &format!("Bearer {tok}"))]).await;
    assert_eq!(r.status, 403, "the old token died with the old run");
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
    let r = get(addr, &format!("/?token={tok}"), &[("Host", &hst)]).await;
    let cookie = format!("bathys_s={}", session_cookie(&r).unwrap());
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
        for cred in [("Authorization", bearer.as_str()), ("Cookie", cookie.as_str())] {
            let r = get(addr, "/app/main.js", &[("Host", bad), cred]).await;
            assert_eq!(r.status, 403, "Host {bad:?} with {}", cred.0);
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
        let r = get(addr, "/app/main.js", &[("Host", &hst), ("Cookie", &cookie), ("Origin", o)]).await;
        assert_eq!(r.status, 403, "Origin {o:?}");
        // Cross-site WebSocket hijacking with the session cookie.
        let s = TcpStream::connect(addr).await.unwrap();
        assert_eq!(ws_over(s, &hst, "ws", &[("Cookie", &cookie), ("Origin", o)]).await.err(), Some(403), "{o:?}");
    }
    // Two Host or two Origin headers, one of them right: refused.
    let ok_origin = format!("http://{hst}");
    for headers in [
        vec![("Host", hst.as_str()), ("Host", "evil.example"), ("Cookie", cookie.as_str())],
        vec![("Host", "evil.example"), ("Host", hst.as_str()), ("Cookie", cookie.as_str())],
        vec![
            ("Host", hst.as_str()),
            ("Origin", ok_origin.as_str()),
            ("Origin", "http://evil.example"),
            ("Cookie", cookie.as_str()),
        ],
        vec![("Host", hst.as_str()), ("Authorization", bearer.as_str()), ("Authorization", "Bearer 00")],
    ] {
        assert_eq!(get(addr, "/app/main.js", &headers).await.status, 403, "{headers:?}");
    }
    // A wrong token next to a right cookie is a refusal, not a fallback.
    let r = get(addr, "/app/main.js", &[("Host", &hst), ("Cookie", &cookie), ("Authorization", "Bearer 00")]).await;
    assert_eq!(r.status, 403);
    // An absolute request target naming another host does not change the Host rule.
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = TcpStream::connect(addr).await.unwrap();
        let req = format!("GET http://evil.example/app/main.js HTTP/1.1\r\nHost: evil.example\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n");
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
        let r = get(addr, path, &[("Host", &hst), ("Cookie", &cookie)]).await;
        assert!(r.status == 404 || r.status == 400, "{path}: {}", r.status);
        assert!(!String::from_utf8_lossy(&r.body).contains(&tok), "{path}");
        assert!(!r.headers.iter().any(|(_, v)| v.contains(&tok)), "{path}");
    }
    h.shutdown().await;
}
