// SPDX-License-Identifier: GPL-2.0-or-later
//! The hostd client: a WebSocket (`/api/ws`) over hostd's unix socket (SPEC §8.1, §8.2). The
//! CLI says `hello {client: "cli"}`; hostd checks the peer credentials, so the connection is
//! trusted when it is the user's own. Requests carry increasing ids; pushes that arrive while a
//! response is awaited are kept for the caller (`consent.request`).

use std::collections::VecDeque;
use std::path::Path;
use std::time::Duration;

use bathys_proto::api::{Push, Request, ServerMessage};
use bathys_proto::rpc::Outcome;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::UnixStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

/// A failed call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallError {
    /// hostd is not running (or its socket is not there).
    Unreachable(String),
    /// The connection broke or hostd sent something that is not §8.2.
    Protocol(String),
    /// hostd answered with an error.
    Op {
        /// §5.2 code.
        code: String,
        /// Message (hostd's words).
        message: String,
    },
    /// No answer in time.
    Timeout,
    /// The params are not valid for the op (checked before sending).
    Invalid(String),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallError::Unreachable(m) => write!(f, "hostd is not reachable: {m}"),
            CallError::Protocol(m) => write!(f, "hostd connection: {}", crate::text::esc(m)),
            CallError::Op { code, message } => write!(f, "{code}: {}", crate::text::esc(message)),
            CallError::Timeout => write!(f, "hostd did not answer in time"),
            CallError::Invalid(m) => write!(f, "{}", crate::text::esc(m)),
        }
    }
}

/// A connected client.
pub struct Client {
    ws: WebSocketStream<UnixStream>,
    next_id: u64,
    /// Pushes received so far and not yet taken.
    pub pushes: VecDeque<Push>,
    /// `hello`'s result.
    pub hello: Value,
    timeout: Duration,
}

impl Client {
    /// Connect to `socket` and say hello.
    pub async fn connect(socket: &Path) -> Result<Client, CallError> {
        let stream = UnixStream::connect(socket)
            .await
            .map_err(|e| CallError::Unreachable(format!("{}: {e}", socket.display())))?;
        let (ws, _) = tokio::time::timeout(
            Duration::from_secs(10),
            tokio_tungstenite::client_async("ws://localhost/api/ws", stream),
        )
        .await
        .map_err(|_| CallError::Timeout)?
        .map_err(|e| CallError::Protocol(format!("WebSocket handshake: {e}")))?;
        let mut c =
            Client { ws, next_id: 1, pushes: VecDeque::new(), hello: Value::Null, timeout: Duration::from_secs(60) };
        let h = c.call("hello", json!({"client": "cli", "version": env!("CARGO_PKG_VERSION")})).await?;
        c.hello = h;
        Ok(c)
    }

    /// Is this connection trusted (hostd's answer to `hello`)?
    pub fn trusted(&self) -> bool {
        self.hello["trusted"] == true
    }

    /// Call `op` with `p` and wait for its response (pushes are queued).
    pub async fn call(&mut self, op: &str, p: Value) -> Result<Value, CallError> {
        let p = bathys_proto::api::normalize_params(op, &p).map_err(|e| CallError::Invalid(e.message))?;
        let id = self.next_id;
        self.next_id += 1;
        let req = Request { id, op: op.to_owned(), p };
        let text = serde_json::to_string(&req).map_err(|e| CallError::Protocol(e.to_string()))?;
        self.ws.send(Message::Text(text.into())).await.map_err(|e| CallError::Protocol(e.to_string()))?;
        let deadline = tokio::time::Instant::now() + self.timeout;
        loop {
            let m = tokio::time::timeout_at(deadline, self.ws.next()).await.map_err(|_| CallError::Timeout)?;
            let m = match m {
                Some(Ok(m)) => m,
                Some(Err(e)) => return Err(CallError::Protocol(e.to_string())),
                None => return Err(CallError::Protocol("hostd closed the connection".into())),
            };
            let t = match m {
                Message::Text(t) => t.to_string(),
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => continue,
                Message::Binary(_) => return Err(CallError::Protocol("binary frame".into())),
                Message::Close(_) => return Err(CallError::Protocol("hostd closed the connection".into())),
            };
            match serde_json::from_str::<ServerMessage>(&t) {
                Ok(ServerMessage::Push(p)) => self.pushes.push_back(p),
                Ok(ServerMessage::Response(r)) if r.id == id => {
                    return match r.outcome {
                        Outcome::Ok(v) => Ok(v),
                        Outcome::Err(e) => Err(CallError::Op { code: e.code.as_str().to_owned(), message: e.message }),
                    }
                }
                Ok(ServerMessage::Response(_)) => continue,
                Err(e) => return Err(CallError::Protocol(format!("not a §8.2 message: {e}"))),
            }
        }
    }

    /// Close politely.
    pub async fn close(mut self) {
        let _ = self.ws.close(None).await;
    }
}
