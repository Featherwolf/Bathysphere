// SPDX-License-Identifier: GPL-2.0-or-later
//! Shared pieces of the CDP tests (`tests/steam_cdp.rs`, `tests/e2e_shim.rs`): a TLS site that
//! plays `https://steamloopback.host`, headless Chromium with its DevTools port, a second
//! DevTools client that drives the page (as Decky would be), and waits on layers and events.
//! Tests skip with a message when Chromium is not installed (`BATHYS_TEST_CHROMIUM` overrides
//! `/opt/pw-browsers/chromium`); with `BATHYS_TEST_REQUIRE_CHROMIUM=1` (CI sets it) they fail
//! instead.

#![allow(dead_code)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bathys_hostd::events::{Event, Received};
use bathys_proto::layers::LayerState;
use bathys_steam::cdp::{list_targets, CdpEndpoint, CdpSession};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const STEAM_URL: &str = "https://steamloopback.host/";
pub const DECOY_URL: &str = "https://decoy.example.test/";

// ---------------------------------------------------------------------------------------------
// The TLS site
// ---------------------------------------------------------------------------------------------

pub type Pages = Arc<Mutex<HashMap<String, (&'static str, Vec<u8>)>>>;

/// Serve `pages` (path → content type, body) over TLS on 127.0.0.1; returns the port.
pub async fn serve(pages: Pages) -> u16 {
    let key = rcgen::KeyPair::generate().unwrap();
    let params = rcgen::CertificateParams::new(
        ["steamloopback.host", "decoy.example.test", "store.steampowered.com"].map(String::from).to_vec(),
    )
    .unwrap();
    let cert = params.self_signed(&key).unwrap();
    let der = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
    let mut cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], der)
        .unwrap();
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else { return };
            let acceptor = acceptor.clone();
            let pages = pages.clone();
            tokio::spawn(async move {
                let Ok(mut s) = acceptor.accept(tcp).await else { return };
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut tmp).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&tmp[..n]),
                    }
                }
                let line = String::from_utf8_lossy(&buf).lines().next().unwrap_or_default().to_owned();
                let path = line.split(' ').nth(1).unwrap_or("/").split('?').next().unwrap_or("/").to_owned();
                // `/stall/<ms>` answers after that long: a page that fetches it synchronously is busy as long, without
                // spinning a core.
                if let Some(ms) = path.strip_prefix("/stall/").and_then(|ms| ms.parse().ok()) {
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                }
                let page = pages.lock().unwrap().get(&path).cloned();
                let (status, ctype, body) = match page {
                    Some((t, b)) => ("200 OK", t, b),
                    None => ("404 Not Found", "text/plain", b"not found".to_vec()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes()).await;
                let _ = s.write_all(&body).await;
                let _ = s.shutdown().await;
            });
        }
    });
    port
}

pub fn double_pages() -> Pages {
    let page = r#"<!doctype html><html><head><title>SharedJSContext</title><meta charset="utf-8">
<script>globalThis.CLSTAMP = "11272995";</script></head><body>fake SharedJSContext</body></html>"#;
    let mut m = HashMap::new();
    m.insert("/".to_owned(), ("text/html; charset=utf-8", page.as_bytes().to_vec()));
    Arc::new(Mutex::new(m))
}

// ---------------------------------------------------------------------------------------------
// Chromium
// ---------------------------------------------------------------------------------------------

pub struct Chromium {
    child: Child,
    /// The DevTools port.
    pub port: u16,
    _profile: tempfile::TempDir,
}

impl Drop for Chromium {
    fn drop(&mut self) {
        // The binary may be a wrapper script: end the whole process group.
        if let Some(pid) = rustix::process::Pid::from_raw(self.child.id() as i32) {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `BATHYS_TEST_REQUIRE_CHROMIUM=1`: a missing or unstartable Chromium fails the test instead of
/// skipping it, so CI cannot pass without running the Chromium tests.
pub fn chromium_required() -> bool {
    std::env::var_os("BATHYS_TEST_REQUIRE_CHROMIUM").is_some_and(|v| v == "1")
}

pub fn chromium_bin() -> Option<PathBuf> {
    let p = std::env::var_os("BATHYS_TEST_CHROMIUM")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/opt/pw-browsers/chromium".into());
    p.is_file().then_some(p)
}

/// Start headless Chromium with a DevTools port of its own choosing and `steamloopback.host` and
/// `decoy.example.test` mapped to the test site; opens `STEAM_URL`.
pub async fn chromium(site_port: u16) -> Option<Chromium> {
    use std::os::unix::process::CommandExt;
    let Some(bin) = chromium_bin() else {
        assert!(!chromium_required(), "no Chromium (set BATHYS_TEST_CHROMIUM) and BATHYS_TEST_REQUIRE_CHROMIUM=1");
        eprintln!("SKIP: no Chromium (set BATHYS_TEST_CHROMIUM)");
        return None;
    };
    let profile = tempfile::Builder::new().prefix("bathys-chromium-").tempdir().unwrap();
    let spawned = Command::new(&bin)
        .args([
            "--headless=new",
            "--no-sandbox",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-extensions",
            "--disable-background-networking",
            "--disable-dev-shm-usage",
            "--ignore-certificate-errors",
            // The test site is local: never through an HTTP(S) proxy from the environment.
            "--no-proxy-server",
            "--remote-debugging-address=127.0.0.1",
            "--remote-debugging-port=0",
        ])
        .arg(format!("--user-data-dir={}", profile.path().display()))
        .arg(format!(
            "--host-resolver-rules=MAP steamloopback.host 127.0.0.1:{site_port}, MAP decoy.example.test 127.0.0.1:{site_port}, MAP store.steampowered.com 127.0.0.1:{site_port}"
        ))
        .arg(STEAM_URL)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    let child = match spawned {
        Ok(child) => child,
        Err(e) => {
            assert!(!chromium_required(), "cannot start Chromium {}: {e}", bin.display());
            eprintln!("SKIP: cannot start Chromium {}: {e}", bin.display());
            return None;
        }
    };
    let mut c = Chromium { child, port: 0, _profile: profile };
    let file = c._profile.path().join("DevToolsActivePort");
    for _ in 0..200 {
        if let Some(port) =
            std::fs::read_to_string(&file).ok().and_then(|t| t.lines().next().and_then(|l| l.trim().parse().ok()))
        {
            c.port = port;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_ne!(c.port, 0, "Chromium wrote no DevToolsActivePort");
    // The page has loaded.
    page_target(c.port, STEAM_URL).await;
    Some(c)
}

/// The page whose URL is `url`.
pub async fn page_target(port: u16, url: &str) -> String {
    let mut seen = Vec::new();
    for _ in 0..200 {
        if let Ok(ts) = list_targets(&CdpEndpoint::localhost(port), Duration::from_secs(2)).await {
            if let Some(t) = ts.iter().find(|t| t.target_type == "page" && t.url == url && t.title == "SharedJSContext")
            {
                return t.web_socket_debugger_url.clone().expect("ws url");
            }
            seen = ts.into_iter().map(|t| (t.target_type, t.title, t.url)).collect();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no SharedJSContext page at {url}; targets: {seen:?}");
}

/// Open another tab at `url` (`PUT /json/new`).
pub async fn open_tab(port: u16, url: &str) {
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(
        format!("PUT /json/new?{url} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    // The DevTools HTTP server may keep the connection open: the status line is enough.
    let mut out = vec![0u8; 4096];
    let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut out)).await.expect("a /json/new answer").unwrap();
    assert!(out[..n].starts_with(b"HTTP/1.1 200"), "{}", String::from_utf8_lossy(&out[..n]));
}

// ---------------------------------------------------------------------------------------------
// The test's own DevTools client (another client on the same page, as Decky would be)
// ---------------------------------------------------------------------------------------------

/// One `Runtime.evaluate` of the driver may take this long (a hung page fails the test instead
/// of hanging it).
pub const EVAL_TIMEOUT: Duration = Duration::from_secs(10);
/// [`Driver::until`] gives up after this.
pub const UNTIL_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Driver {
    /// The session.
    pub s: CdpSession,
}

impl Driver {
    pub async fn attach(port: u16, url: &str) -> Driver {
        let ws = page_target(port, url).await;
        Driver { s: CdpSession::connect(&ws).await.expect("driver session") }
    }

    /// Attach to the page whose URL is `url`, whatever its title.
    pub async fn attach_url(port: u16, url: &str) -> Driver {
        for _ in 0..200 {
            let ts = list_targets(&CdpEndpoint::localhost(port), Duration::from_secs(2)).await.unwrap_or_default();
            if let Some(ws) =
                ts.into_iter().find(|t| t.target_type == "page" && t.url == url).and_then(|t| t.web_socket_debugger_url)
            {
                return Driver { s: CdpSession::connect(&ws).await.expect("driver session") };
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("no page at {url}");
    }

    pub async fn eval(&self, expr: &str) -> Value {
        match tokio::time::timeout(EVAL_TIMEOUT, self.s.evaluate_value(expr)).await {
            Ok(r) => r.unwrap_or_else(|e| panic!("evaluate {expr}: {e}")),
            Err(_) => panic!("evaluate {expr}: no answer within {EVAL_TIMEOUT:?}"),
        }
    }

    pub async fn eval_lossy(&self, expr: &str) -> Option<Value> {
        tokio::time::timeout(EVAL_TIMEOUT, self.s.evaluate_value(expr)).await.ok()?.ok()
    }

    /// Poll `expr` until it is neither null nor false, for at most [`UNTIL_TIMEOUT`] in all
    /// (each evaluation bounded by [`EVAL_TIMEOUT`]).
    pub async fn until(&self, expr: &str, what: &str) -> Value {
        let deadline = tokio::time::Instant::now() + UNTIL_TIMEOUT;
        while tokio::time::Instant::now() < deadline {
            if let Some(v) = self.eval_lossy(expr).await {
                if !v.is_null() && v != json!(false) {
                    return v;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("timed out waiting for {what} ({expr})");
    }
}

pub async fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..300 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

/// Wait until a layer's health is one of `states`; the panic names the last health seen. Up to 40 s: loading shim-l3
/// may take its 5 s start and then 30 s of asking whether it ran (§7.1), as on a machine busy with other tests.
pub async fn wait_layer(ctx: &bathys_hostd::ctx::HostCtx, l3: bool, states: &[LayerState]) {
    for _ in 0..800 {
        let h = ctx.layer_health();
        if states.contains(&if l3 { h.l3.state } else { h.l2.state }) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let h = ctx.layer_health();
    panic!("timed out waiting for {} in {states:?}: {:?}", if l3 { "L3" } else { "L2" }, if l3 { h.l3 } else { h.l2 });
}

pub async fn next_event<T>(
    sub: &mut bathys_hostd::events::Subscription,
    what: &str,
    mut f: impl FnMut(&Event) -> Option<T>,
) -> T {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(Received::Event(e)) = sub.recv().await {
                if let Some(t) = f(&e) {
                    return t;
                }
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {what}"))
}
