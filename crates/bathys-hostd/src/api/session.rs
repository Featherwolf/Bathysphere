// SPDX-License-Identifier: GPL-2.0-or-later
//! One WebSocket session (§8.2). Owner: M4.
//!
//! The connection registers in [`crate::clients::ClientHub`] with a bounded outbound queue as
//! its sink. Text frames are requests; each runs in its own task (at most
//! [`MAX_IN_FLIGHT`] at a time) and its response is queued like a push. A binary frame or a
//! frame that is not a well-formed request envelope ends the session (the client is broken or
//! hostile; a request with a readable `id` but bad params gets an `EINVAL` response instead).
//! A session ends when its listener closes (`stop`), when hostd ends it (a paired device was
//! revoked or expired: every request of a device connection checks that the device is still
//! paired), when an unpaired LAN session reaches its lifetime (`ApiConfig::unpaired_session_ttl`), or
//! when the client goes.

use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, watch, Semaphore};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

use bathys_proto::api::{Push, Request, Response};

use super::ops;
use super::server::ApiState;
use crate::clients::ClientSink;
use crate::types::{ClientClass, Endpoint, ErrorCode};

/// Outbound messages queued per connection before it counts as stuck and is dropped.
pub const OUT_QUEUE: usize = 512;
/// Requests a connection may have in flight.
pub const MAX_IN_FLIGHT: usize = 32;

#[derive(Debug)]
struct WsSink {
    tx: mpsc::Sender<Message>,
}

impl ClientSink for WsSink {
    fn send(&self, push: &Push) -> bool {
        match serde_json::to_string(push) {
            Ok(text) => self.tx.try_send(Message::text(text)).is_ok(),
            Err(e) => {
                tracing::error!(ev = %push.ev, error = %e, "cannot serialize a push");
                true
            }
        }
    }
}

/// The access class a connection starts with, before `hello` (§8.1): unix-socket peers and the
/// web UI's TCP connections are local until they say which client they are; a LAN connection
/// is a paired device or unpaired.
pub fn initial_class(endpoint: &Endpoint) -> ClientClass {
    match endpoint {
        Endpoint::Unix { .. } | Endpoint::Loopback | Endpoint::Shim { .. } | Endpoint::StorePage { .. } => {
            ClientClass::Local
        }
        Endpoint::Lan { device_id: Some(_) } => ClientClass::Remote,
        Endpoint::Lan { device_id: None } => ClientClass::Unpaired,
    }
}

fn response_message(r: &Response) -> Option<Message> {
    match serde_json::to_string(r) {
        Ok(t) => Some(Message::text(t)),
        Err(e) => {
            tracing::error!(error = %e, "cannot serialize a response");
            None
        }
    }
}

/// Run a session until the client closes, the transport fails, `stop` fires or hostd ends it.
pub async fn run<S>(state: Arc<ApiState>, ws: WebSocketStream<S>, endpoint: Endpoint, mut stop: watch::Receiver<bool>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let ctx = state.ctx.clone();
    let (mut sink, mut stream) = ws.split();
    let (tx, mut rx) = mpsc::channel::<Message>(OUT_QUEUE);
    let class = initial_class(&endpoint);
    let device = match &endpoint {
        Endpoint::Lan { device_id } => device_id.clone(),
        _ => None,
    };
    let conn = ctx.clients().register(endpoint, Some(class), Arc::new(WsSink { tx: tx.clone() }));
    let (kill_tx, mut kill) = watch::channel(false);
    state.track(conn, device.clone(), kill_tx);
    tracing::debug!(%conn, "API session opened");

    let writer = tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            if sink.send(m).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });

    let in_flight = Arc::new(Semaphore::new(MAX_IN_FLIGHT));
    // An unpaired LAN session lives only as long as a pairing code (it holds one of the few
    // unpaired slots; anyone on the LAN can open one).
    let unpaired = class == ClientClass::Unpaired;
    let deadline = tokio::time::sleep(state.cfg.unpaired_session_ttl);
    tokio::pin!(deadline);
    loop {
        let msg = tokio::select! {
            m = stream.next() => m,
            _ = stop.changed() => break,
            _ = kill.changed() => break,
            _ = &mut deadline, if unpaired => {
                tracing::debug!(%conn, "unpaired LAN session timed out");
                break;
            }
        };
        let text = match msg {
            Some(Ok(Message::Text(t))) => t,
            Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => continue,
            Some(Ok(Message::Binary(_))) => {
                tracing::debug!(%conn, "binary frame; closing the session");
                break;
            }
            Some(Ok(Message::Close(_))) | None => break,
            Some(Err(e)) => {
                tracing::debug!(%conn, error = %e, "WebSocket error; closing the session");
                break;
            }
        };
        // A device that was revoked or expired is gone at its next request.
        if let Some(id) = &device {
            if !state.pairing.touch(ctx.clock(), id) {
                tracing::info!(%conn, "remote device is no longer paired; closing the session");
                break;
            }
        }
        let req: Request = match serde_json::from_str(text.as_str()) {
            Ok(r) => r,
            Err(e) => {
                // An envelope we cannot read has no id to answer; try to recover one so a
                // client with one malformed request still learns why.
                let id = serde_json::from_str::<serde_json::Value>(text.as_str())
                    .ok()
                    .and_then(|v| v.get("id").and_then(serde_json::Value::as_u64))
                    .filter(|id| *id <= bathys_proto::strict::MAX_SAFE_INTEGER);
                match id {
                    Some(id) => {
                        let r = Response::err(id, ErrorCode::Einval, format!("invalid request: {e}"));
                        if let Some(m) = response_message(&r) {
                            let _ = tx.send(m).await;
                        }
                        continue;
                    }
                    None => {
                        tracing::debug!(%conn, "unreadable request envelope; closing the session");
                        break;
                    }
                }
            }
        };
        let Ok(permit) = in_flight.clone().acquire_owned().await else { break };
        let state = state.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            let r = ops::dispatch(&state, conn, req).await;
            if let Some(m) = response_message(&r) {
                let _ = tx.send(m).await;
            }
            drop(permit);
        });
    }
    state.untrack(conn);
    ctx.clients().unregister(conn);
    drop(tx);
    let _ = writer.await;
    tracing::debug!(%conn, "API session closed");
}
