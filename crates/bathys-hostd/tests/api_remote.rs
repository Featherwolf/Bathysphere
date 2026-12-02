// SPDX-License-Identifier: GPL-2.0-or-later
//! M4: remote (phone) access (§8.1, §8.2, §8.5): the LAN port over TLS 1.3 only with the
//! certificate whose fingerprint pairing shows, what an unpaired connection may do, pairing
//! with its brute-force limits, device tokens (bearer or the WebSocket subprotocol, never a
//! cookie), what a paired device may not do, and revocation.

mod api_support;
mod harness;

use std::net::SocketAddr;
use std::time::Duration;

use serde_json::{json, Value};

use api_support::{fingerprint, get_over, host, peer_cert, pinned_client, tls_connect, wait_for, ws_over, WsClient};
use bathys_hostd::types::{ClientKind, ErrorCode};
use harness::{assert_code, Client, Harness};

type Tls = tokio_rustls::client::TlsStream<tokio::net::TcpStream>;

struct Remote {
    h: Harness,
    home: Client,
    lan: SocketAddr,
    fingerprint: String,
    code: String,
}

async fn remote() -> Remote {
    remote_with(harness::HarnessBuilder::new()).await
}

async fn remote_with(b: harness::HarnessBuilder) -> Remote {
    let h = b.start().await;
    let web = h.paths.web_dir();
    std::fs::create_dir_all(web.join("app")).unwrap();
    std::fs::write(web.join("index.html"), b"<!doctype html>").unwrap();
    std::fs::write(web.join("app/main.js"), b"1").unwrap();
    let mut home = h.connect(ClientKind::Home).await;
    home.request("settings.set", json!({"key": "remote.enabled", "value": true})).await.unwrap();
    let api = h.ctx().svc().api.clone();
    wait_for("the LAN listener", Duration::from_secs(2), || api.lan_addr().is_some()).await;
    let lan = api.lan_addr().unwrap();
    let s = home.request("remote.pair.start", json!({})).await.unwrap();
    Remote {
        fingerprint: s["fingerprint"].as_str().unwrap().to_owned(),
        code: s["code"].as_str().unwrap().to_owned(),
        h,
        home,
        lan,
    }
}

impl Remote {
    async fn tls(&self) -> Tls {
        tls_connect(self.lan, pinned_client(Some(self.fingerprint.clone()), &[&rustls::version::TLS13]))
            .await
            .expect("TLS 1.3")
    }

    async fn ws(&self, headers: &[(&str, &str)]) -> Result<WsClient<Tls>, u16> {
        ws_over(self.tls().await, &host(self.lan), "wss", headers).await
    }

    fn wrong_code(&self) -> String {
        let n: u32 = self.code.parse().unwrap();
        format!("{:06}", (n + 1) % 1_000_000)
    }
}

async fn pair(ws: &mut WsClient<Tls>, code: &str) -> Result<Value, bathys_hostd::types::RpcError> {
    ws.request("remote.pair.complete", json!({"code": code, "deviceName": "Phone"})).await
}

#[tokio::test]
async fn tls13_only_with_the_paired_fingerprint() {
    let r = remote().await;
    let s = r.tls().await;
    assert_eq!(fingerprint(&peer_cert(&s)), r.fingerprint, "the certificate Home shows the fingerprint of");
    assert_eq!(s.get_ref().1.protocol_version(), Some(rustls::ProtocolVersion::TLSv1_3));
    // A TLS 1.2-only client gets no session.
    assert!(tls_connect(r.lan, pinned_client(None, &[&rustls::version::TLS12])).await.is_err());
    // There is no plaintext listener on the LAN port.
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut plain = tokio::net::TcpStream::connect(r.lan).await.unwrap();
        plain
            .write_all(format!("GET / HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", host(r.lan)).as_bytes())
            .await
            .unwrap();
        let mut raw = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(5), plain.read_to_end(&mut raw)).await;
        assert!(!raw.starts_with(b"HTTP/"), "plain HTTP is not served: {:?}", String::from_utf8_lossy(&raw));
    }
    r.h.shutdown().await;
}

#[tokio::test]
async fn unpaired_connections_load_the_page_and_may_only_pair() {
    let r = remote().await;
    let hst = host(r.lan);
    let page = get_over(r.tls().await, "/", &[("Host", &hst)]).await;
    assert_eq!(page.status, 200, "the pairing page loads without a token");
    assert_eq!(page.header("cross-origin-resource-policy"), Some("same-origin"));
    assert!(page.header("set-cookie").is_none());
    assert_eq!(get_over(r.tls().await, "/app/main.js", &[("Host", &hst)]).await.status, 200);
    assert_eq!(
        get_over(r.tls().await, "/plugin-assets/io.example.a.b/assets/i.png", &[("Host", &hst)]).await.status,
        403
    );
    assert_eq!(get_over(r.tls().await, "/media/io.example.a.b?u=x", &[("Host", &hst)]).await.status, 403);
    // Only §8.1's paths exist on the LAN port.
    assert_eq!(get_over(r.tls().await, "/other", &[("Host", &hst)]).await.status, 404);
    // Host must be the interface address; Origin must match it over https.
    assert_eq!(get_over(r.tls().await, "/", &[("Host", "phone.example:33772")]).await.status, 403);
    assert_eq!(get_over(r.tls().await, "/", &[("Host", &hst), ("Origin", &format!("http://{hst}"))]).await.status, 403);
    assert_eq!(
        get_over(r.tls().await, "/", &[("Host", &hst), ("Origin", &format!("https://{hst}"))]).await.status,
        200
    );
    // A device token that is not one is refused (not treated as unpaired).
    assert_eq!(
        get_over(r.tls().await, "/", &[("Host", &hst), ("Authorization", &format!("Bearer {}", "0".repeat(64)))])
            .await
            .status,
        403
    );
    // The loopback token means nothing on the LAN port.
    let tok = std::fs::read_to_string(r.h.paths.token_path()).unwrap();
    assert_eq!(
        get_over(r.tls().await, "/", &[("Host", &hst), ("Authorization", &format!("Bearer {}", tok.trim()))])
            .await
            .status,
        403
    );

    let mut ws = r.ws(&[]).await.expect("unpaired upgrade");
    assert_code(ws.request("hello", json!({"client": "web", "version": "x"})).await, ErrorCode::Eperm);
    for op in ["plugins.list", "health", "settings.get", "remote.devices", "consent.pending"] {
        assert_code(ws.request(op, json!({})).await, ErrorCode::Eperm);
    }
    assert!(ws.push_named("plugins.changed", Duration::from_millis(200)).await.is_none(), "no pushes to unpaired");
    r.h.shutdown().await;
}

#[tokio::test]
async fn five_wrong_codes_spend_the_code_and_ten_attempts_a_minute() {
    let mut r = remote().await;
    let mut ws = r.ws(&[]).await.unwrap();
    let wrong = r.wrong_code();
    for _ in 0..5 {
        assert_code(pair(&mut ws, &wrong).await, ErrorCode::Eperm);
    }
    assert_code(pair(&mut ws, &r.code).await, ErrorCode::Eperm);
    // A new code: attempts 7..10 are still allowed this minute, then everything is ERATE,
    // even the right code, on any connection.
    let s = r.home.request("remote.pair.start", json!({})).await.unwrap();
    let code = s["code"].as_str().unwrap().to_owned();
    let other = format!("{:06}", (code.parse::<u32>().unwrap() + 7) % 1_000_000);
    for _ in 0..4 {
        assert_code(pair(&mut ws, &other).await, ErrorCode::Eperm);
    }
    let mut ws2 = ws_over(
        tls_connect(r.lan, pinned_client(Some(r.fingerprint.clone()), &[&rustls::version::TLS13])).await.unwrap(),
        &host(r.lan),
        "wss",
        &[],
    )
    .await
    .unwrap();
    assert_code(pair(&mut ws2, &code).await, ErrorCode::Erate);
    assert_eq!(r.home.request("remote.devices", json!({})).await.unwrap(), json!([]));
    r.h.shutdown().await;
}

#[tokio::test]
async fn paired_device_uses_its_token_but_not_the_forbidden_ops_and_is_revocable() {
    let mut r = remote().await;
    let hst = host(r.lan);
    let mut ws = r.ws(&[]).await.unwrap();
    let paired = pair(&mut ws, &r.code).await.expect("the right code pairs");
    let token = paired["token"].as_str().unwrap().to_owned();
    let device = paired["deviceId"].as_str().unwrap().to_owned();
    assert_eq!(token.len(), 64);
    assert_code(pair(&mut ws, &r.code).await, ErrorCode::Eperm);
    let stored = std::fs::read_to_string(r.h.paths.state_dir.join("remote-devices.json")).unwrap();
    assert!(!stored.contains(&token), "only the hash is stored");

    // The device token on `/` is checked and sets no cookie.
    let page = get_over(r.tls().await, &format!("/?token={token}"), &[("Host", &hst)]).await;
    assert_eq!(page.status, 200);
    assert!(page.header("set-cookie").is_none(), "no session cookie");
    let bearer = format!("Bearer {token}");
    assert_eq!(
        get_over(
            r.tls().await,
            "/plugin-assets/io.example.a.b/assets/i.png",
            &[("Host", &hst), ("Authorization", &bearer)]
        )
        .await
        .status,
        404
    );
    assert_eq!(
        get_over(
            r.tls().await,
            "/plugin-assets/io.example.a.b/assets/i.png",
            &[("Host", &hst), ("Cookie", "bathys_s=x")]
        )
        .await
        .status,
        403,
        "a cookie is no credential"
    );

    let protocols = format!("bathysphere.v1, bathysphere.token.{token}");
    let mut dev = r
        .ws(&[("Sec-WebSocket-Protocol", &protocols), ("Origin", &format!("https://{hst}"))])
        .await
        .expect("device upgrade");
    let hello = dev.request("hello", json!({"client": "home", "version": "x"})).await.unwrap();
    assert_eq!(hello["trusted"], json!(false), "remote devices are never trusted");
    dev.request("plugins.list", json!({})).await.unwrap();
    dev.request("health", json!({})).await.unwrap();
    for (op, p) in [
        ("remote.devices", json!({})),
        ("install.start", json!({"source": "catalog", "id": "io.example.a.b"})),
        ("plugin.uninstall", json!({"id": "io.example.a.b"})),
        ("plugin.enable", json!({"id": "io.example.a.b"})),
        ("plugin.rollback", json!({"id": "io.example.a.b"})),
        ("update.apply", json!({"id": "io.example.a.b"})),
        ("settings.set", json!({"key": "autoUpdate", "value": false})),
        ("consent.answer", json!({"consentId": "0".repeat(32), "accept": true})),
        ("remote.revoke", json!({"deviceId": device})),
        ("remote.pair.complete", json!({"code": "000000", "deviceName": "x"})),
    ] {
        assert_code(dev.request(op, p).await, ErrorCode::Eperm);
    }
    let mut dev2 = r.ws(&[("Authorization", &bearer)]).await.expect("bearer upgrade");
    dev2.request("hello", json!({"client": "web", "version": "x"})).await.unwrap();

    // The device is listed for trusted (and local web) clients; revoking ends it at once.
    let list = r.home.request("remote.devices", json!({})).await.unwrap();
    assert_eq!(list[0]["deviceId"], json!(device));
    assert_eq!(list[0]["name"], json!("Phone"));
    r.home.request("remote.revoke", json!({"deviceId": device})).await.unwrap();
    assert!(dev.closed_within(Duration::from_secs(2)).await, "revoked device's connections close");
    assert!(dev2.closed_within(Duration::from_secs(2)).await);
    assert_eq!(get_over(r.tls().await, "/", &[("Host", &hst), ("Authorization", &bearer)]).await.status, 403);
    // Its token in the subprotocol is refused too; without one the connection is unpaired.
    assert_eq!(r.ws(&[("Sec-WebSocket-Protocol", &protocols)]).await.err(), Some(403));
    let mut again = r.ws(&[]).await.unwrap();
    assert_code(again.request("hello", json!({"client": "web", "version": "x"})).await, ErrorCode::Eperm);

    // Turning remote access off closes the LAN port and its connections.
    r.home.request("settings.set", json!({"key": "remote.enabled", "value": false})).await.unwrap();
    let api = r.h.ctx().svc().api.clone();
    wait_for("the LAN listener to close", Duration::from_secs(1), || api.lan_addr().is_none()).await;
    assert!(again.closed_within(Duration::from_secs(1)).await);
    r.h.shutdown().await;
}

/// Attack from anyone on the LAN while remote access is on: open unpaired WebSocket sessions
/// (no credential is needed for them) and keep them open so that the port's connection slots
/// run out and paired phones can no longer connect. Unpaired sessions get a few slots of their
/// own and live only as long as a pairing code.
#[tokio::test]
async fn unpaired_sessions_cannot_hold_the_lan_port() {
    use bathys_hostd::api::server::MAX_UNPAIRED_SESSIONS;
    let ttl = Duration::from_millis(1500);
    let mut r = remote_with(harness::HarnessBuilder::new().configure(move |c| c.api.unpaired_session_ttl = ttl)).await;
    // A phone pairs first.
    let mut ws = r.ws(&[]).await.unwrap();
    let token = pair(&mut ws, &r.code).await.expect("pairs")["token"].as_str().unwrap().to_owned();
    drop(ws);
    let bearer = format!("Bearer {token}");
    // The attacker fills every unpaired slot and asks for one more.
    let t0 = tokio::time::Instant::now();
    let mut held = Vec::new();
    for _ in 0..MAX_UNPAIRED_SESSIONS {
        let mut w = None;
        // The phone's closed session may still hold its slot for a moment.
        for _ in 0..50 {
            match r.ws(&[]).await {
                Ok(c) => {
                    w = Some(c);
                    break;
                }
                Err(503) => tokio::time::sleep(Duration::from_millis(20)).await,
                Err(e) => panic!("upgrade failed with {e}"),
            }
        }
        held.push(w.expect("an unpaired slot"));
    }
    assert_eq!(r.ws(&[]).await.err(), Some(503), "no more unpaired sessions");
    // The paired phone is not affected.
    let mut dev = r.ws(&[("Authorization", &bearer)]).await.expect("a paired device still connects");
    dev.request("hello", json!({"client": "web", "version": "x"})).await.unwrap();
    dev.request("plugins.list", json!({})).await.unwrap();
    // Idle unpaired sessions are closed after their lifetime, and their slots come back.
    for w in &mut held {
        assert!(w.closed_within(ttl + Duration::from_secs(2)).await, "an idle unpaired session is closed");
    }
    assert!(t0.elapsed() >= ttl - Duration::from_millis(100));
    let mut fresh = None;
    for _ in 0..50 {
        if let Ok(c) = r.ws(&[]).await {
            fresh = Some(c);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut fresh = fresh.expect("a slot is free again");
    assert_code(pair(&mut fresh, "000000").await, ErrorCode::Eperm);
    // The paired session stays.
    dev.request("plugins.list", json!({})).await.unwrap();
    r.home.request("settings.set", json!({"key": "remote.enabled", "value": false})).await.unwrap();
    r.h.shutdown().await;
}
