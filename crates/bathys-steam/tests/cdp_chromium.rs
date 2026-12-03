// SPDX-License-Identifier: GPL-2.0-or-later
//! The CDP client against real headless Chromium serving a fake Steam page (title
//! `SharedJSContext`): target discovery, `Runtime.evaluate` results and errors, timeouts, events.
//! (hostd injects the shim itself on a [`CdpSession`], SPEC §7.1; this crate has no injector.)
//!
//! Chromium is looked up at `$BATHYS_CHROMIUM`, then `/opt/pw-browsers/chromium`. If neither
//! exists at run time the browser test prints `SKIPPED` and returns (it cannot be `#[ignore]`d
//! dynamically); everything else runs regardless.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bathys_steam::cdp::{find_target, list_targets, CdpEndpoint, CdpError, CdpSession, EvaluateOptions, TargetMatcher};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn chromium() -> Option<PathBuf> {
    let candidates =
        [std::env::var_os("BATHYS_CHROMIUM").map(PathBuf::from), Some(PathBuf::from("/opt/pw-browsers/chromium"))];
    candidates.into_iter().flatten().find(|p| p.is_file())
}

struct Browser {
    child: Child,
    port: u16,
    _profile: tempfile::TempDir,
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn start_browser(exe: &PathBuf, url: &str) -> Browser {
    let profile = tempfile::tempdir().unwrap();
    let child = Command::new(exe)
        .args([
            "--headless=new",
            "--no-sandbox",
            "--remote-debugging-port=0",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-gpu",
            "--disable-extensions",
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-sync",
            "--disable-popup-blocking",
        ])
        .arg(format!("--user-data-dir={}", profile.path().display()))
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start chromium");
    // With port 0 Chromium picks a free port and writes it to DevToolsActivePort.
    let port_file = profile.path().join("DevToolsActivePort");
    let deadline = Instant::now() + Duration::from_secs(30);
    let port = loop {
        if let Ok(s) = std::fs::read_to_string(&port_file) {
            if let Some(p) = s.lines().next().and_then(|l| l.trim().parse::<u16>().ok()) {
                break p;
            }
        }
        assert!(Instant::now() < deadline, "Chromium did not open its DevTools port");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    Browser { child, port, _profile: profile }
}

/// Serves `<title>SharedJSContext</title>` for `/routes/...` and counts page loads.
async fn start_page_server() -> (u16, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let loads = Arc::new(AtomicUsize::new(0));
    let counter = loads.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else { break };
            let counter = counter.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let (status, body) = if path.starts_with("/routes/") {
                    counter.fetch_add(1, Ordering::SeqCst);
                    ("200 OK", "<!doctype html><html><head><title>SharedJSContext</title></head><body>fake Steam</body></html>")
                } else {
                    ("404 Not Found", "")
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
                let _ = s.shutdown().await;
            });
        }
    });
    (port, loads)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_against_headless_chromium() {
    let Some(exe) = chromium() else {
        eprintln!("SKIPPED: Chromium not found (set BATHYS_CHROMIUM or install /opt/pw-browsers/chromium)");
        return;
    };
    let (page_port, _loads) = start_page_server().await;
    let start_url = format!("http://127.0.0.1:{page_port}/routes/library/home");
    let browser = start_browser(&exe, &start_url).await;
    let endpoint = CdpEndpoint::localhost(browser.port);
    let matcher = TargetMatcher::with_url_markers([format!("http://127.0.0.1:{page_port}/routes/")]);

    // --- target discovery ---------------------------------------------------------------
    let deadline = Instant::now() + Duration::from_secs(20);
    let target = loop {
        if let Ok(Some(t)) = find_target(&endpoint, &matcher, Duration::from_secs(3)).await {
            break t;
        }
        assert!(Instant::now() < deadline, "SharedJSContext page never appeared");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(target.title, "SharedJSContext");
    assert_eq!(target.target_type, "page");
    let targets = list_targets(&endpoint, Duration::from_secs(3)).await.unwrap();
    assert!(
        TargetMatcher::shared_context().find(&targets).is_none(),
        "the shared-context rule requires a steamloopback.host URL, which the fake page does not have"
    );

    // --- CDP client ---------------------------------------------------------------------
    let s = CdpSession::connect_target(&target).await.unwrap();
    // The connection's TCP addresses (hostd finds the far end in /proc/net/tcp* with them).
    let (ours, theirs) = s.addrs().expect("a TCP connection");
    assert_eq!(theirs.port(), browser.port);
    assert!(theirs.ip().is_loopback() && ours.ip().is_loopback());
    assert_ne!(ours.port(), browser.port);
    assert_eq!(s.evaluate("1 + 1", &EvaluateOptions::default()).await.unwrap(), json!(2));
    assert_eq!(
        s.evaluate_value("Promise.resolve({a: [1, 'x'], b: null})").await.unwrap(),
        json!({"a": [1, "x"], "b": null})
    );
    assert_eq!(
        s.evaluate_value("new Promise(r => setTimeout(() => r(document.title), 50))").await.unwrap(),
        json!("SharedJSContext")
    );
    assert_eq!(s.evaluate_value("undefined").await.unwrap(), Value::Null);
    assert_eq!(s.evaluate_value("0/0").await.unwrap(), json!("NaN"));
    let not_awaited = s
        .evaluate_raw("Promise.resolve(5)", &EvaluateOptions { return_by_value: false, ..Default::default() })
        .await
        .unwrap();
    assert_eq!(not_awaited.subtype.as_deref(), Some("promise"));
    match s.evaluate_value("throw new Error('boom')").await {
        Err(CdpError::Exception(e)) => {
            assert_eq!(e.message(), "Error: boom");
            assert!(e.text.starts_with("Uncaught"));
        }
        other => panic!("expected exception, got {other:?}"),
    }
    match s.evaluate_value("Promise.reject(new Error('nope'))").await {
        Err(CdpError::Exception(e)) => assert_eq!(e.message(), "Error: nope"),
        other => panic!("expected rejection, got {other:?}"),
    }
    match s.evaluate_value("throw 42").await {
        Err(CdpError::Exception(e)) => assert_eq!(e.value, Some(json!(42))),
        other => panic!("expected exception, got {other:?}"),
    }
    match s.call("Nonexistent.method", json!({})).await {
        Err(CdpError::Protocol { code, .. }) => assert_eq!(code, -32601),
        other => panic!("expected protocol error, got {other:?}"),
    }
    let slow = EvaluateOptions::awaiting().with_timeout(Duration::from_millis(300));
    assert!(matches!(s.evaluate("new Promise(() => {})", &slow).await, Err(CdpError::Timeout(_))));
    assert_eq!(s.evaluate("'still usable'", &EvaluateOptions::default()).await.unwrap(), json!("still usable"));
    // Events: enable Page, reload, see the load event.
    let mut events = s.events();
    s.call("Page.enable", json!({})).await.unwrap();
    s.evaluate("location.reload()", &EvaluateOptions::default()).await.unwrap();
    let got_load = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Ok(ev) = events.recv().await {
                if ev.method == "Page.loadEventFired" {
                    break;
                }
            }
        }
    })
    .await;
    assert!(got_load.is_ok(), "no Page.loadEventFired after reload");
    s.close().await;
    assert!(s.is_closed());
    assert_eq!(s.evaluate("1", &EvaluateOptions::default()).await.unwrap_err(), CdpError::Disconnected);

    // Browser gone: the endpoint is unreachable.
    drop(browser);
    assert!(matches!(
        list_targets(&endpoint, Duration::from_secs(2)).await,
        Err(CdpError::Unreachable { .. }) | Err(CdpError::InvalidResponse(_))
    ));
}
