// SPDX-License-Identifier: GPL-2.0-or-later
//! The Injector against a scripted fake DevTools server, for target churn and protocol
//! misbehaviour that a real browser does not produce on demand: `/json` listing two matching
//! targets in alternating order, a target whose WebSocket URL changes, a socket dropped
//! mid-session, and protocol errors from the probe.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bathys_steam::cdp::{CdpEndpoint, InjectScript, Injector, InjectorConfig, InjectorState, InjectorStatus, TargetMatcher};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::Message;

/// A fake page: its document "origin" and the marker values the injector stored in it.
#[derive(Default)]
struct Page {
    origin: f64,
    marks: serde_json::Map<String, Value>,
    injections: usize,
    connections: usize,
    /// Answer probes with a protocol error this many more times.
    probe_errors: usize,
    /// `userGesture` of every evaluate: (kind, flag).
    gestures: Vec<(&'static str, bool)>,
    /// Replace the document (new origin, no marks) just before the next script evaluation runs,
    /// as if the page reloaded between the injector's probe and its script.
    reload_before_script: bool,
    /// Replace the document right after the next script evaluation ran (between script and mark).
    reload_after_script: bool,
    /// Last line of every script evaluation (the `sourceURL` comment).
    last_lines: Vec<String>,
}

#[derive(Default)]
struct State {
    /// Targets as `(id, title, ws path)`, in `/json` order.
    targets: Vec<(String, String, String)>,
    /// Reverse the order on every `/json` request.
    flip: bool,
    requests: usize,
    pages: HashMap<String, Page>,
    /// Close the socket of this target after the next message.
    drop_next: Option<String>,
}

type Shared = Arc<Mutex<State>>;

async fn start_fake() -> (CdpEndpoint, Shared) {
    let state: Shared = Arc::default();
    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http_port = http.local_addr().unwrap().port();
    let ws_port = ws.local_addr().unwrap().port();

    let st = state.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = http.accept().await else { break };
            let st = st.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf).await;
                let body = {
                    let mut g = st.lock().unwrap();
                    g.requests += 1;
                    let mut list: Vec<Value> = g
                        .targets
                        .iter()
                        .map(|(id, title, path)| {
                            json!({"id": id, "title": title, "type": "page",
                                   "url": "https://steamloopback.host/routes/",
                                   "webSocketDebuggerUrl": format!("ws://127.0.0.1:{ws_port}{path}")})
                        })
                        .collect();
                    if g.flip && g.requests.is_multiple_of(2) {
                        list.reverse();
                    }
                    Value::Array(list).to_string()
                };
                let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                let _ = s.write_all(resp.as_bytes()).await;
            });
        }
    });

    let st = state.clone();
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = ws.accept().await else { break };
            let st = st.clone();
            tokio::spawn(async move {
                let path = Arc::new(Mutex::new(String::new()));
                let p2 = path.clone();
                // The callback's signature (and its large error type) is fixed by tungstenite.
                #[allow(clippy::result_large_err)]
                let cb = move |req: &Request, resp: Response| {
                    *p2.lock().unwrap() = req.uri().path().to_owned();
                    Ok(resp)
                };
                let Ok(mut sock) = tokio_tungstenite::accept_hdr_async(s, cb).await else { return };
                let path = path.lock().unwrap().clone();
                let id = path.rsplit('/').next().unwrap_or_default().to_owned();
                st.lock().unwrap().pages.entry(id.clone()).or_default().connections += 1;
                while let Some(Ok(msg)) = sock.next().await {
                    let Message::Text(t) = msg else { continue };
                    let req: Value = serde_json::from_str(t.as_str()).unwrap();
                    let reply = handle(&st, &id, &req);
                    if sock.send(Message::text(reply.to_string())).await.is_err() {
                        break;
                    }
                    let drop_now = {
                        let mut g = st.lock().unwrap();
                        if g.drop_next.as_deref() == Some(id.as_str()) {
                            g.drop_next = None;
                            true
                        } else {
                            false
                        }
                    };
                    if drop_now {
                        // Abrupt: no close frame.
                        drop(sock);
                        return;
                    }
                }
            });
        }
    });
    (CdpEndpoint::localhost(http_port), state)
}

/// Pull the last `m["<name>"] = "<value>";` out of an injector expression.
fn parse_assign(expr: &str) -> Option<(String, String)> {
    let at = expr.rfind("m[")?;
    let rest = &expr[at + 2..];
    let close = rest.find("] = ")?;
    let name: String = serde_json::from_str(&rest[..close]).ok()?;
    let after = &rest[close + 4..];
    let end = after.find(';')?;
    let value: String = serde_json::from_str(&after[..end]).ok()?;
    Some((name, value))
}

/// The token in the mark expression's `m["<name>"] !== "<token>")` check.
fn parse_expected(expr: &str) -> Option<String> {
    let at = expr.find("] !== ")?;
    let rest = &expr[at + 6..];
    let end = rest.find(')')?;
    serde_json::from_str(&rest[..end]).ok()
}

fn handle(st: &Shared, id: &str, req: &Value) -> Value {
    let msg_id = req["id"].clone();
    let method = req["method"].as_str().unwrap_or_default();
    let mut g = st.lock().unwrap();
    let page = g.pages.entry(id.to_owned()).or_default();
    if method != "Runtime.evaluate" {
        return json!({"id": msg_id, "result": {}});
    }
    let expr = req["params"]["expression"].as_str().unwrap_or_default();
    let gesture = req["params"]["userGesture"].as_bool().unwrap_or(false);
    if expr.contains("Object.assign({}, m)") {
        page.gestures.push(("probe", gesture));
        if page.probe_errors > 0 {
            page.probe_errors -= 1;
            return json!({"id": msg_id, "error": {"code": -32000, "message": "Execution context was destroyed."}});
        }
        let value = json!({"origin": page.origin, "marks": page.marks});
        return json!({"id": msg_id, "result": {"result": {"type": "object", "value": value}}});
    }
    if expr.contains("] !== ") {
        // Mark: turn this attempt's token into the nonce, only where the token is.
        page.gestures.push(("mark", gesture));
        let (name, nonce) = parse_assign(expr).expect("mark expression");
        let expected = parse_expected(expr).expect("mark token");
        let ok = page.marks.get(&name).and_then(Value::as_str) == Some(expected.as_str());
        if ok {
            page.marks.insert(name, Value::String(nonce));
        }
        return json!({"id": msg_id, "result": {"result": {"type": "boolean", "value": ok}}});
    }
    // Script: the suffix records its token in the document it runs in.
    assert!(expr.contains("\n;var {} = ((() => {"), "script without the run suffix: {expr}");
    page.gestures.push(("script", gesture));
    page.last_lines.push(expr.lines().last().unwrap_or_default().to_owned());
    if std::mem::take(&mut page.reload_before_script) {
        page.origin += 1.0;
        page.marks.clear();
        page.injections = 0;
    }
    let (name, token) = parse_assign(expr).expect("run suffix");
    page.marks.insert(name, Value::String(token));
    page.injections += 1;
    if std::mem::take(&mut page.reload_after_script) {
        page.origin += 1.0;
        page.marks.clear();
        page.injections = 0;
    }
    json!({"id": msg_id, "result": {"result": {"type": "undefined"}}})
}

fn cfg(endpoint: CdpEndpoint) -> InjectorConfig {
    InjectorConfig {
        endpoint,
        matcher: TargetMatcher::decky(),
        poll_interval: Duration::from_millis(50),
        request_timeout: Duration::from_secs(2),
        ..InjectorConfig::default()
    }
}

async fn wait(rx: &mut tokio::sync::watch::Receiver<InjectorStatus>, what: &str, f: impl FnMut(&InjectorStatus) -> bool) -> InjectorStatus {
    let got = match tokio::time::timeout(Duration::from_secs(10), rx.wait_for(f)).await {
        Ok(Ok(s)) => Some(s.clone()),
        _ => None,
    };
    got.unwrap_or_else(|| panic!("timed out waiting for {what}; last status: {:?}", *rx.borrow()))
}

fn target(id: &str, title: &str) -> (String, String, String) {
    (id.to_owned(), title.to_owned(), format!("/devtools/page/{id}"))
}

#[tokio::test]
async fn churn_in_json_order_does_not_flap_between_targets() {
    let (ep, st) = start_fake().await;
    {
        let mut g = st.lock().unwrap();
        g.targets = vec![target("A", "SharedJSContext"), target("B", "Steam")];
        g.flip = true;
    }
    let h = Injector::spawn(cfg(ep), vec![InjectScript::new("shim", "1")]);
    let mut rx = h.subscribe();
    let first = wait(&mut rx, "injected", |s| s.state == InjectorState::Injected).await;
    let chosen = first.target_id.clone().unwrap();
    // Let it poll /json many times while the order keeps flipping.
    let polls_before = st.lock().unwrap().requests;
    while st.lock().unwrap().requests < polls_before + 12 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let s = h.status();
    assert_eq!(s.target_id.as_deref(), Some(chosen.as_str()), "stays on the target it chose");
    assert_eq!(s.injections, 1);
    {
        let g = st.lock().unwrap();
        let total_conns: usize = g.pages.values().map(|p| p.connections).sum();
        assert_eq!(total_conns, 1, "no reconnects while the chosen target is still listed");
        assert_eq!(g.pages[&chosen].injections, 1);
        // Probing and marking do not hand the page a user gesture; the script does (like Decky).
        let gestures = &g.pages[&chosen].gestures;
        assert!(gestures.iter().filter(|(k, _)| *k != "script").all(|(_, g)| !*g), "{gestures:?}");
        assert!(gestures.iter().any(|(k, g)| *k == "script" && *g));
    }

    // The chosen target goes away: the other one is used and injected.
    let other = if chosen == "A" { "B" } else { "A" };
    st.lock().unwrap().targets.retain(|(id, _, _)| id == other);
    let s = wait(&mut rx, "moved to the other target", |s| {
        s.state == InjectorState::Injected && s.target_id.as_deref() == Some(other)
    })
    .await;
    assert_eq!(s.injections, 2);
    h.stop().await;
}

#[tokio::test]
async fn websocket_url_change_dropped_socket_and_probe_errors() {
    let (ep, st) = start_fake().await;
    st.lock().unwrap().targets = vec![target("A", "SharedJSContext")];
    let h = Injector::spawn(cfg(ep), vec![InjectScript::new("shim", "1")]);
    let mut rx = h.subscribe();
    wait(&mut rx, "injected", |s| s.state == InjectorState::Injected).await;

    // Same id, new WebSocket URL (a new renderer behind the same target): reconnect. The fake
    // keeps the page's marks, so nothing needs injecting again.
    st.lock().unwrap().targets[0].2 = "/devtools/page/A?renderer=2".into();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while st.lock().unwrap().pages["A"].connections < 2 {
        assert!(std::time::Instant::now() < deadline, "did not reconnect after the URL changed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(st.lock().unwrap().pages["A"].injections, 1);

    // The socket is dropped without a close frame: the injector notices and reconnects.
    st.lock().unwrap().drop_next = Some("A".into());
    while st.lock().unwrap().pages["A"].connections < 3 {
        assert!(std::time::Instant::now() < deadline, "did not reconnect after the socket dropped");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    wait(&mut rx, "connected again", |s| s.connected && s.state == InjectorState::Injected).await;

    // A new document (origin changes, marks gone) whose first probes fail like a navigation
    // in progress: the error is reported, then the injection happens.
    {
        let mut g = st.lock().unwrap();
        let p = g.pages.get_mut("A").unwrap();
        p.origin = 2.0;
        p.marks.clear();
        p.probe_errors = 3;
    }
    let s = wait(&mut rx, "re-injected after probe errors", |s| s.injections >= 2 && s.state == InjectorState::Injected).await;
    assert!(s.last_error.is_none());
    assert_eq!(st.lock().unwrap().pages["A"].injections, 2);
    h.stop().await;
}

#[tokio::test]
async fn reload_racing_the_injection_still_injects_exactly_once() {
    let (ep, st) = start_fake().await;
    st.lock().unwrap().targets = vec![target("A", "SharedJSContext")];
    st.lock().unwrap().pages.entry("A".into()).or_default().reload_before_script = true;
    let h = Injector::spawn(cfg(ep), vec![InjectScript::new("shim", "1")]);
    let mut rx = h.subscribe();
    wait(&mut rx, "injected", |s| s.state == InjectorState::Injected).await;
    // Let several polls pass: the document that got the script is marked, so no second run.
    let polls = st.lock().unwrap().requests;
    while st.lock().unwrap().requests < polls + 8 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(st.lock().unwrap().pages["A"].injections, 1, "reload between probe and script: one run");
    assert_eq!(h.status().injections, 1);

    // Reload between the script and the mark: the script ran in a document that is gone, the new
    // one gets it (once) on the next pass.
    {
        let mut g = st.lock().unwrap();
        let p = g.pages.get_mut("A").unwrap();
        p.origin += 1.0;
        p.marks.clear();
        p.injections = 0;
        p.reload_after_script = true;
    }
    wait(&mut rx, "re-injected", |s| s.injections >= 2 && s.state == InjectorState::Injected).await;
    let polls = st.lock().unwrap().requests;
    while st.lock().unwrap().requests < polls + 8 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(st.lock().unwrap().pages["A"].injections, 1, "reload between script and mark: one run in the new document");
    h.stop().await;
}

#[tokio::test]
async fn script_names_cannot_break_out_of_the_source_url_comment() {
    let (ep, st) = start_fake().await;
    st.lock().unwrap().targets = vec![target("A", "SharedJSContext")];
    let h = Injector::spawn(cfg(ep), vec![InjectScript::new("evil\nthrow 1//", "1")]);
    let mut rx = h.subscribe();
    let s = wait(&mut rx, "injected", |s| s.state == InjectorState::Injected).await;
    assert_eq!(s.injected_scripts, ["evil\nthrow 1//"], "the status keeps the real name");
    assert_eq!(st.lock().unwrap().pages["A"].last_lines, ["//# sourceURL=bathysphere://inject/evil_throw_1__"]);
    h.stop().await;
}
