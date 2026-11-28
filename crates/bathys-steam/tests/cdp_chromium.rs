// SPDX-License-Identifier: GPL-2.0-or-later
//! The CDP client and the Injector against real headless Chromium serving a fake Steam page
//! (title `SharedJSContext`), plus Injector states that need no browser.
//!
//! Chromium is looked up at `$BATHYS_CHROMIUM`, then `/opt/pw-browsers/chromium`. If neither
//! exists at run time the browser test prints `SKIPPED` and returns (it cannot be `#[ignore]`d
//! dynamically); everything else runs regardless.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bathys_steam::cdp::{
    find_target, list_targets, CdpEndpoint, CdpError, CdpSession, EvaluateOptions, InjectScript, Injector,
    InjectorConfig, InjectorState, InjectorStatus, TargetMatcher,
};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn chromium() -> Option<PathBuf> {
    let candidates = [std::env::var_os("BATHYS_CHROMIUM").map(PathBuf::from), Some(PathBuf::from("/opt/pw-browsers/chromium"))];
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

async fn wait_status(
    rx: &mut tokio::sync::watch::Receiver<InjectorStatus>,
    what: &str,
    f: impl FnMut(&InjectorStatus) -> bool,
) -> InjectorStatus {
    let got = match tokio::time::timeout(Duration::from_secs(20), rx.wait_for(f)).await {
        Ok(Ok(s)) => Some(s.clone()),
        _ => None,
    };
    got.unwrap_or_else(|| panic!("timed out waiting for {what}; last status: {:?}", *rx.borrow()))
}

async fn eval(s: &CdpSession, expr: &str) -> Value {
    // The page may be mid-navigation; retry briefly.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match s.evaluate_value(expr).await {
            Ok(v) => return v,
            Err(e) if Instant::now() < deadline => {
                let _ = e;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(e) => panic!("evaluate {expr}: {e}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_and_injector_against_headless_chromium() {
    let Some(exe) = chromium() else {
        eprintln!("SKIPPED: Chromium not found (set BATHYS_CHROMIUM or install /opt/pw-browsers/chromium)");
        return;
    };
    let (page_port, loads) = start_page_server().await;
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
        TargetMatcher::decky().find(&targets).is_none(),
        "Decky's rule requires a steamloopback.host URL, which the fake page does not have"
    );

    // --- CDP client ---------------------------------------------------------------------
    let s = CdpSession::connect_target(&target).await.unwrap();
    assert_eq!(s.evaluate("1 + 1", &EvaluateOptions::default()).await.unwrap(), json!(2));
    assert_eq!(s.evaluate_value("Promise.resolve({a: [1, 'x'], b: null})").await.unwrap(), json!({"a": [1, "x"], "b": null}));
    assert_eq!(
        s.evaluate_value("new Promise(r => setTimeout(() => r(document.title), 50))").await.unwrap(),
        json!("SharedJSContext")
    );
    assert_eq!(s.evaluate_value("undefined").await.unwrap(), Value::Null);
    assert_eq!(s.evaluate_value("0/0").await.unwrap(), json!("NaN"));
    let not_awaited = s.evaluate_raw("Promise.resolve(5)", &EvaluateOptions { return_by_value: false, ..Default::default() }).await.unwrap();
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
    // The Injector's run suffix (`;var {} = (..., {});`) keeps the script's completion value, an
    // awaited promise and a leading "use strict" directive, and declares no global.
    let suffix = "\n;var {} = ((() => { window.__sfx = (window.__sfx || 0) + 1; })(), {});";
    assert_eq!(s.evaluate(&format!("1 + 1{suffix}"), &EvaluateOptions::default()).await.unwrap(), json!(2));
    assert_eq!(s.evaluate_value(&format!("Promise.resolve(7){suffix}")).await.unwrap(), json!(7));
    assert_eq!(
        s.evaluate_value(&format!("'use strict';\n(function () {{ return this === undefined; }})(){suffix}")).await.unwrap(),
        json!(true)
    );
    match s.evaluate_value(&format!("throw new Error('first'){suffix}")).await {
        Err(CdpError::Exception(e)) => assert_eq!(e.message(), "Error: first"),
        other => panic!("expected exception, got {other:?}"),
    }
    assert_eq!(s.evaluate_value("window.__sfx").await.unwrap(), json!(3), "the suffix runs only after the script completed");
    assert_eq!(s.evaluate_value("Object.keys(window).filter(k => k.startsWith('__')).sort()").await.unwrap(), json!(["__sfx"]));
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

    // --- Injector -----------------------------------------------------------------------
    let script = InjectScript::new(
        "test",
        "window.__bathysCount = (window.__bathysCount || 0) + 1; window.__bathysToken = 'tok-123';",
    );
    let cfg = InjectorConfig { endpoint: endpoint.clone(), matcher: matcher.clone(), ..InjectorConfig::default() };
    assert_eq!(cfg.poll_interval, Duration::from_secs(2));
    let handle = Injector::spawn(cfg, vec![script.clone()]);
    let mut st = handle.subscribe();
    let s1 = wait_status(&mut st, "first injection", |s| s.state == InjectorState::Injected).await;
    assert!(s1.connected);
    assert_eq!(s1.target_id.as_deref(), Some(target.id.as_str()));
    assert_eq!(s1.injections, 1);
    assert_eq!(s1.injected_scripts, ["test"]);
    assert!(s1.injected_at.is_some() && s1.last_error.is_none());
    let json_status = serde_json::to_value(&s1).unwrap();
    assert_eq!(json_status["state"], "injected");
    assert!(json_status["injectedAt"].as_u64().unwrap() > 1_600_000_000_000);

    let probe = CdpSession::connect_target(&target).await.unwrap();
    assert_eq!(eval(&probe, "window.__bathysToken").await, json!("tok-123"));
    assert_eq!(eval(&probe, "window.__bathysCount").await, json!(1));
    assert_eq!(eval(&probe, "Object.keys(window).includes('__bathysphereInjected')").await, json!(false));
    let origin1 = eval(&probe, "performance.timeOrigin").await;
    // Polling must not inject again into the same document.
    tokio::time::sleep(Duration::from_millis(4500)).await;
    assert_eq!(handle.status().injections, 1);
    assert_eq!(eval(&probe, "window.__bathysCount").await, json!(1));
    assert!(handle.session().is_some());

    // In-place reload: same target id and URL, new document -> re-injected.
    let loads_before = loads.load(Ordering::SeqCst);
    probe.evaluate("location.reload()", &EvaluateOptions::default()).await.unwrap();
    let s2 = wait_status(&mut st, "re-injection after reload", |s| s.injections >= 2 && s.state == InjectorState::Injected).await;
    assert_eq!(s2.target_id, s1.target_id, "reload keeps the target id");
    assert!(loads.load(Ordering::SeqCst) > loads_before);
    assert_ne!(eval(&probe, "performance.timeOrigin").await, origin1);
    assert_eq!(eval(&probe, "window.__bathysCount").await, json!(1), "exactly once in the new document");
    assert_eq!(eval(&probe, "window.__bathysToken").await, json!("tok-123"));

    // Navigation to another route: URL changes, re-injected.
    probe
        .evaluate("location.href = '/routes/other-page'", &EvaluateOptions::default())
        .await
        .unwrap();
    let s3 = wait_status(&mut st, "re-injection after navigation", |s| {
        s.injections >= 3 && s.state == InjectorState::Injected && s.target_url.as_deref().is_some_and(|u| u.ends_with("/routes/other-page"))
    })
    .await;
    assert_eq!(s3.target_id, s1.target_id);
    assert_eq!(eval(&probe, "window.__bathysCount").await, json!(1));

    // Adding a script injects only the new one.
    let l3 = InjectScript::new("l3", "window.__bathysL3 = 'on';");
    handle.set_scripts(vec![script.clone(), l3.clone()]);
    let s4 = wait_status(&mut st, "second script", |s| s.injected_scripts == ["test", "l3"]).await;
    assert_eq!(s4.injections, 4);
    assert_eq!(eval(&probe, "window.__bathysL3").await, json!("on"));
    assert_eq!(eval(&probe, "window.__bathysCount").await, json!(1));

    // Awaited and strict-mode scripts behave as when evaluated alone.
    let awaited = InjectScript {
        name: "async".into(),
        source: "new Promise(r => setTimeout(() => { window.__bathysAwaited = 1; r(); }, 300))".into(),
        await_promise: true,
    };
    let strict = InjectScript::new("strict", "'use strict';\nwindow.__bathysStrict = (function () { return this === undefined; })();");
    handle.set_scripts(vec![script.clone(), l3.clone(), awaited, strict]);
    let s4b = wait_status(&mut st, "awaited and strict scripts", |s| s.injected_scripts.len() == 4).await;
    assert_eq!(s4b.state, InjectorState::Injected);
    assert_eq!(eval(&probe, "window.__bathysAwaited").await, json!(1), "marked only after the promise settled");
    assert_eq!(eval(&probe, "window.__bathysStrict").await, json!(true));
    assert_eq!(eval(&probe, "window.__bathysCount").await, json!(1));
    handle.set_scripts(vec![script.clone(), l3.clone()]);
    wait_status(&mut st, "back to two scripts", |s| s.injected_scripts == ["test", "l3"]).await;

    // A throwing script: reported, backed off (not retried on every poll), and recoverable.
    let bad = InjectScript::new("bad", "window.__badCount = (window.__badCount || 0) + 1; throw new Error('bad script');");
    handle.set_scripts(vec![script.clone(), l3.clone(), bad]);
    let s5 = wait_status(&mut st, "failure", |s| s.state == InjectorState::Failed).await;
    let err = s5.last_error.clone().unwrap();
    assert!(err.contains("bad") && err.contains("bad script"), "{err}");
    assert_eq!(s5.injected_scripts, ["test", "l3"]);
    tokio::time::sleep(Duration::from_millis(3000)).await;
    assert_eq!(eval(&probe, "window.__badCount").await, json!(1), "backoff: not retried within 3 s");
    handle.set_scripts(vec![script.clone(), l3.clone()]);
    wait_status(&mut st, "recovery", |s| s.state == InjectorState::Injected).await;

    // The target is replaced (as when Steam restarts its web helper): new id -> re-injected.
    let old_id = target.id.clone();
    let new_url = format!("http://127.0.0.1:{page_port}/routes/restarted");
    probe
        .evaluate(&format!("void window.open({})", json!(new_url)), &EvaluateOptions::default())
        .await
        .unwrap();
    // Wait for the new tab to load, then close the old one.
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let ts = list_targets(&endpoint, Duration::from_secs(3)).await.unwrap();
        if ts.iter().any(|t| t.id != old_id && t.url == new_url && t.title == "SharedJSContext") {
            break;
        }
        assert!(Instant::now() < deadline, "new tab never loaded");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let _ = probe.call("Page.close", json!({})).await;
    let s6 = wait_status(&mut st, "injection into the new target", |s| {
        s.state == InjectorState::Injected && s.target_id.as_deref().is_some_and(|id| id != old_id)
    })
    .await;
    assert_eq!(s6.target_url.as_deref(), Some(new_url.as_str()));
    assert_eq!(s6.injected_scripts, ["test", "l3"]);
    let new_target = list_targets(&endpoint, Duration::from_secs(3))
        .await
        .unwrap()
        .into_iter()
        .find(|t| Some(&t.id) == s6.target_id.as_ref())
        .unwrap();
    let probe2 = CdpSession::connect_target(&new_target).await.unwrap();
    assert_eq!(eval(&probe2, "window.__bathysToken").await, json!("tok-123"));

    // Stop: the task ends, the status says so, and nothing is injected afterwards.
    let mut watcher = handle.subscribe();
    let injections_at_stop = handle.status().injections;
    handle.stop().await;
    let last = watcher.borrow_and_update().clone();
    assert_eq!(last.state, InjectorState::Stopped);
    assert!(!last.connected);
    probe2.evaluate("location.reload()", &EvaluateOptions::default()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(3000)).await;
    assert_eq!(eval(&probe2, "typeof window.__bathysToken").await, json!("undefined"));
    assert_eq!(watcher.borrow().injections, injections_at_stop);

    // Browser gone: the endpoint is unreachable.
    probe2.close().await;
    drop(browser);
    assert!(matches!(
        list_targets(&endpoint, Duration::from_secs(2)).await,
        Err(CdpError::Unreachable { .. }) | Err(CdpError::InvalidResponse(_))
    ));
}

#[tokio::test]
async fn injector_reports_unreachable_and_no_target() {
    // Closed port.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead = l.local_addr().unwrap().port();
    drop(l);
    let h = Injector::spawn(
        InjectorConfig { endpoint: CdpEndpoint::localhost(dead), poll_interval: Duration::from_millis(100), ..Default::default() },
        vec![InjectScript::new("x", "1")],
    );
    let mut st = h.subscribe();
    let s = wait_status(&mut st, "unreachable", |s| s.state == InjectorState::Unreachable).await;
    assert!(s.last_error.unwrap().contains("cannot reach"));
    assert!(!s.connected);
    h.stop().await;

    // An endpoint whose /json lists only non-matching targets.
    let srv = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = srv.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = srv.accept().await else { break };
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf).await;
                let body = r#"[{"id":"A","title":"Steam Big Picture Mode","type":"page","url":"https://steamloopback.host/routes/","webSocketDebuggerUrl":"ws://127.0.0.1:1/devtools/page/A"}]"#;
                let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                let _ = s.write_all(resp.as_bytes()).await;
            });
        }
    });
    let h = Injector::spawn(
        InjectorConfig { endpoint: CdpEndpoint::localhost(port), poll_interval: Duration::from_millis(100), ..Default::default() },
        vec![],
    );
    let mut st = h.subscribe();
    let s = wait_status(&mut st, "no target", |s| s.state == InjectorState::NoTarget).await;
    assert!(s.target_id.is_none());
    drop(h); // Dropping the handle stops the task too.
}
