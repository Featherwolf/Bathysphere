// SPDX-License-Identifier: GPL-2.0-or-later
//! An async DevTools WebSocket session to one target.
//!
//! [`CdpSession`] is cheap to clone (all clones share one connection). A background task owns
//! the socket: it writes queued commands, routes responses to their callers by `id`, and
//! broadcasts events (`{"method": …, "params": …}` without `id`) to every
//! [`CdpSession::events`] subscriber. When the socket closes, pending calls fail with
//! [`CdpError::Disconnected`]. Dropping the last clone closes the connection.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;

use super::{CdpError, JsException, TargetInfo, DEFAULT_TIMEOUT};

/// Largest incoming message accepted.
const MAX_MESSAGE: usize = 64 * 1024 * 1024;

/// A protocol event.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CdpEvent {
    /// Event name, e.g. `Page.loadEventFired`.
    pub method: String,
    /// Event parameters (`Null` if absent).
    pub params: Value,
}

/// Options for [`CdpSession::evaluate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvaluateOptions {
    /// `awaitPromise`: wait for a returned promise to settle.
    pub await_promise: bool,
    /// `returnByValue`: return the value as JSON instead of an object handle.
    pub return_by_value: bool,
    /// `userGesture` (Decky sets it; some Steam APIs check for a user activation).
    pub user_gesture: bool,
    /// Our timeout for the reply (the script itself is not interrupted); `None` = session default.
    pub timeout: Option<Duration>,
    /// `contextId`: the execution context to evaluate in; `None` = the page's main world.
    pub context_id: Option<i64>,
}

impl Default for EvaluateOptions {
    fn default() -> Self {
        Self { await_promise: false, return_by_value: true, user_gesture: true, timeout: None, context_id: None }
    }
}

impl EvaluateOptions {
    /// Await promises and return by value.
    pub fn awaiting() -> Self {
        Self { await_promise: true, ..Self::default() }
    }

    /// Set the timeout.
    pub fn with_timeout(mut self, t: Duration) -> Self {
        self.timeout = Some(t);
        self
    }
}

/// A CDP `RemoteObject` (the parts we use).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteObject {
    /// `type`: `object`, `number`, `string`, `undefined`, …
    pub object_type: String,
    /// `subtype`, e.g. `null`, `array`, `error`.
    pub subtype: Option<String>,
    /// `value` (present for primitives and with `returnByValue`).
    pub value: Option<Value>,
    /// `unserializableValue`: `NaN`, `Infinity`, `-0`, bigint literals.
    pub unserializable_value: Option<String>,
    /// `description`.
    pub description: Option<String>,
    /// `objectId` (only without `returnByValue`).
    pub object_id: Option<String>,
}

impl RemoteObject {
    fn from_json(v: &Value) -> Self {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        RemoteObject {
            object_type: s("type").unwrap_or_else(|| "undefined".into()),
            subtype: s("subtype"),
            value: v.get("value").cloned(),
            unserializable_value: s("unserializableValue"),
            description: s("description"),
            object_id: s("objectId"),
        }
    }

    /// The value as JSON: `value` if present, `undefined`/`null` as `Null`, unserializable
    /// numbers as their string form (`"NaN"`, `"123n"`), otherwise the description string.
    pub fn into_json(self) -> Value {
        if let Some(v) = self.value {
            return v;
        }
        if self.object_type == "undefined" || self.subtype.as_deref() == Some("null") {
            return Value::Null;
        }
        if let Some(u) = self.unserializable_value {
            return Value::String(u);
        }
        self.description.map(Value::String).unwrap_or(Value::Null)
    }
}

type Pending = Mutex<HashMap<u64, oneshot::Sender<Result<Value, CdpError>>>>;

struct Shared {
    pending: Pending,
    events: broadcast::Sender<CdpEvent>,
}

struct Inner {
    out: mpsc::UnboundedSender<Message>,
    shared: Arc<Shared>,
    next_id: AtomicU64,
    closed: watch::Receiver<bool>,
    ws_url: String,
    timeout: Duration,
    addrs: Option<(SocketAddr, SocketAddr)>,
}

/// A connection to one DevTools target.
#[derive(Clone)]
pub struct CdpSession {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for CdpSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CdpSession").field("ws_url", &self.inner.ws_url).field("closed", &self.is_closed()).finish()
    }
}

fn dispatch(shared: &Shared, text: &str) {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        tracing::debug!("ignoring non-JSON DevTools message");
        return;
    };
    if let Some(id) = v.get("id").and_then(Value::as_u64) {
        let tx = shared.pending.lock().expect("poisoned").remove(&id);
        if let Some(tx) = tx {
            let r = match v.get("error") {
                Some(err) => Err(CdpError::Protocol {
                    code: err.get("code").and_then(Value::as_i64).unwrap_or(0),
                    message: err.get("message").and_then(Value::as_str).unwrap_or("").to_owned(),
                    data: err.get("data").map(|d| d.as_str().map(str::to_owned).unwrap_or_else(|| d.to_string())),
                }),
                None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
            };
            let _ = tx.send(r);
        }
    } else if let Some(method) = v.get("method").and_then(Value::as_str) {
        let _ = shared
            .events
            .send(CdpEvent { method: method.to_owned(), params: v.get("params").cloned().unwrap_or(Value::Null) });
    }
}

impl CdpSession {
    /// Connect to a target's `ws://…/devtools/page/<id>` URL with the default call timeout.
    pub async fn connect(ws_url: &str) -> Result<Self, CdpError> {
        Self::connect_with_timeout(ws_url, DEFAULT_TIMEOUT).await
    }

    /// Connect to a target from `/json`.
    pub async fn connect_target(target: &TargetInfo) -> Result<Self, CdpError> {
        let url =
            target.web_socket_debugger_url.as_deref().ok_or_else(|| CdpError::NoWebSocketUrl(target.id.clone()))?;
        Self::connect(url).await
    }

    /// Connect; `timeout` bounds the handshake and is the default for every call.
    pub async fn connect_with_timeout(ws_url: &str, timeout: Duration) -> Result<Self, CdpError> {
        if !ws_url.starts_with("ws://") {
            return Err(CdpError::WebSocket(format!("only ws:// URLs are supported: {ws_url}")));
        }
        let config = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE)).max_frame_size(Some(MAX_MESSAGE));
        let (ws, _resp) = match tokio::time::timeout(
            timeout,
            tokio_tungstenite::connect_async_with_config(ws_url, Some(config), true),
        )
        .await
        {
            Ok(Ok(x)) => x,
            Ok(Err(e)) => return Err(CdpError::WebSocket(e.to_string())),
            Err(_) => return Err(CdpError::Timeout(format!("connect {ws_url}"))),
        };
        let tcp = ws.get_ref().get_ref();
        let addrs = tcp.local_addr().ok().zip(tcp.peer_addr().ok());
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Message>();
        let (events, _) = broadcast::channel(256);
        let shared = Arc::new(Shared { pending: Mutex::new(HashMap::new()), events });
        let (closed_tx, closed_rx) = watch::channel(false);
        let task_shared = shared.clone();
        let url = ws_url.to_owned();
        tokio::spawn(async move {
            let (mut sink, mut stream) = ws.split();
            loop {
                tokio::select! {
                    out = out_rx.recv() => match out {
                        Some(m) => {
                            if let Err(e) = sink.send(m).await {
                                tracing::debug!(url = %url, error = %e, "DevTools send failed");
                                break;
                            }
                        }
                        None => {
                            let _ = sink.send(Message::Close(None)).await;
                            break;
                        }
                    },
                    incoming = stream.next() => match incoming {
                        Some(Ok(Message::Text(t))) => dispatch(&task_shared, t.as_str()),
                        Some(Ok(Message::Binary(b))) => dispatch(&task_shared, &String::from_utf8_lossy(&b)),
                        Some(Ok(Message::Close(_))) | None => break,
                        Some(Ok(_)) => {}
                        Some(Err(e)) => {
                            tracing::debug!(url = %url, error = %e, "DevTools socket error");
                            break;
                        }
                    },
                }
            }
            // Refuse new commands first, then fail whatever is still waiting.
            out_rx.close();
            let _ = closed_tx.send(true);
            let drained: Vec<_> = task_shared.pending.lock().expect("poisoned").drain().collect();
            for (_, tx) in drained {
                let _ = tx.send(Err(CdpError::Disconnected));
            }
        });
        Ok(CdpSession {
            inner: Arc::new(Inner {
                out: out_tx,
                shared,
                next_id: AtomicU64::new(1),
                closed: closed_rx,
                ws_url: ws_url.to_owned(),
                timeout,
                addrs,
            }),
        })
    }

    /// The connection's (local, peer) TCP addresses, read when it was made. hostd uses them to
    /// find the peer's socket in `/proc/net/tcp*` and check which process holds it.
    pub fn addrs(&self) -> Option<(SocketAddr, SocketAddr)> {
        self.inner.addrs
    }

    /// The URL this session is connected to.
    pub fn ws_url(&self) -> &str {
        &self.inner.ws_url
    }

    /// True once the socket has closed.
    pub fn is_closed(&self) -> bool {
        *self.inner.closed.borrow()
    }

    /// Resolves when the socket has closed.
    pub async fn closed(&self) {
        let mut rx = self.inner.closed.clone();
        let _ = rx.wait_for(|c| *c).await;
    }

    /// Subscribe to protocol events. Enable a domain (e.g. `Page.enable`) to receive its events.
    pub fn events(&self) -> broadcast::Receiver<CdpEvent> {
        self.inner.shared.events.subscribe()
    }

    /// Send a command and wait for its `result` (session default timeout).
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, CdpError> {
        self.call_with_timeout(method, params, self.inner.timeout).await
    }

    /// Send a command and wait up to `timeout` for its `result`.
    pub async fn call_with_timeout(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, CdpError> {
        if self.is_closed() {
            return Err(CdpError::Disconnected);
        }
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.inner.shared.pending.lock().expect("poisoned").insert(id, tx);
        let remove = || {
            self.inner.shared.pending.lock().expect("poisoned").remove(&id);
        };
        let msg = json!({ "id": id, "method": method, "params": params }).to_string();
        if self.inner.out.send(Message::text(msg)).is_err() {
            remove();
            return Err(CdpError::Disconnected);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(CdpError::Disconnected),
            Err(_) => {
                remove();
                Err(CdpError::Timeout(method.to_owned()))
            }
        }
    }

    /// `Runtime.evaluate`, returning the raw [`RemoteObject`]. A thrown exception (or rejected
    /// promise with `await_promise`) is [`CdpError::Exception`].
    pub async fn evaluate_raw(&self, expression: &str, opts: &EvaluateOptions) -> Result<RemoteObject, CdpError> {
        let mut params = json!({
            "expression": expression,
            "awaitPromise": opts.await_promise,
            "returnByValue": opts.return_by_value,
            "userGesture": opts.user_gesture,
        });
        if let Some(c) = opts.context_id {
            params["contextId"] = json!(c);
        }
        let res =
            self.call_with_timeout("Runtime.evaluate", params, opts.timeout.unwrap_or(self.inner.timeout)).await?;
        if let Some(details) = res.get("exceptionDetails") {
            return Err(CdpError::Exception(JsException::from_details(details)));
        }
        let obj =
            res.get("result").ok_or_else(|| CdpError::InvalidResponse("Runtime.evaluate without result".into()))?;
        Ok(RemoteObject::from_json(obj))
    }

    /// `Runtime.evaluate`, returning the value as JSON (see [`RemoteObject::into_json`]).
    pub async fn evaluate(&self, expression: &str, opts: &EvaluateOptions) -> Result<Value, CdpError> {
        Ok(self.evaluate_raw(expression, opts).await?.into_json())
    }

    /// Shorthand: evaluate with `awaitPromise` and `returnByValue`.
    pub async fn evaluate_value(&self, expression: &str) -> Result<Value, CdpError> {
        self.evaluate(expression, &EvaluateOptions::awaiting()).await
    }

    /// Close the connection (all clones) and wait until it is closed (at most the session
    /// timeout).
    pub async fn close(&self) {
        let _ = self.inner.out.send(Message::Close(None));
        let _ = tokio::time::timeout(self.inner.timeout, self.closed()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_object_values() {
        let o = RemoteObject::from_json(&json!({"type": "number", "value": 2}));
        assert_eq!(o.into_json(), json!(2));
        let o = RemoteObject::from_json(&json!({"type": "undefined"}));
        assert_eq!(o.into_json(), Value::Null);
        let o = RemoteObject::from_json(&json!({"type": "number", "unserializableValue": "NaN", "description": "NaN"}));
        assert_eq!(o.into_json(), json!("NaN"));
        let o =
            RemoteObject::from_json(&json!({"type": "function", "description": "function f() {}", "objectId": "1"}));
        assert_eq!(o.into_json(), json!("function f() {}"));
    }

    #[test]
    fn exception_details() {
        let e = JsException::from_details(&json!({
            "exceptionId": 1, "text": "Uncaught", "lineNumber": 0, "columnNumber": 6,
            "exception": {"type": "object", "subtype": "error", "description": "Error: boom\n    at <anonymous>:1:7"}
        }));
        assert_eq!(e.message(), "Error: boom");
        assert_eq!(e.column, 6);
        let e = JsException::from_details(&json!({"text": "Uncaught", "exception": {"type": "number", "value": 42}}));
        assert_eq!(e.message(), "Uncaught 42");
    }
}
