// SPDX-License-Identifier: GPL-2.0-or-later
//! The hostd connection (SPEC §8.1, §8.2): a WebSocket over the unix socket (`hostd.sock`,
//! upgrade at `/api/ws`), where Home and the overlay are trusted clients (`hello` with client
//! `home` or `overlay`). Raster images come over the same socket through plain HTTP GETs of
//! `/plugin-assets/<id>/<path>` and `/media/<id>?u=<URL>` (§6.4, §8.1); renderers never fetch
//! anything else.
//!
//! The network runs on its own thread with a single-threaded tokio runtime. The UI thread talks
//! to it with [`Client::request`] / [`Client::fetch`] and receives [`NetEvent`]s; every event
//! wakes the UI (`ctx.request_repaint()`). The connection is re-established with backoff when
//! hostd restarts (it restarts on every Game/Desktop switch, §2); after each `hello` the UI
//! re-reads its state.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use bathys_proto::api::{HelloParams, HelloResult, Push, Request, ServerMessage};
use bathys_proto::rpc::{AppId, ErrorCode, Outcome, RpcError};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::{mpsc as tmpsc, Semaphore};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

/// Largest HTTP body accepted for one image (hostd caps remote images at 10 MiB, §6.4).
pub const MAX_FETCH_BYTES: usize = 16 * 1024 * 1024;
/// Images fetched at the same time.
pub const FETCH_CONCURRENCY: usize = 4;
/// The request id `hello` uses; UI requests start at 1.
const HELLO_ID: u64 = 0;

/// Who we are and where hostd is.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// `hostd.sock`.
    pub socket: PathBuf,
    /// `hello.client` (`home` or `overlay`).
    pub kind: bathys_proto::api::ClientKind,
    /// `hello.version`.
    pub version: String,
    /// `hello.homeAppid` (Home only).
    pub home_appid: Option<AppId>,
}

/// What the network thread tells the UI.
#[derive(Debug)]
pub enum NetEvent {
    /// `hello` succeeded.
    Connected(HelloResult),
    /// The connection is gone (or could not be made); retrying.
    Disconnected(String),
    /// A response to [`Client::request`].
    Response {
        /// The id `request` returned.
        id: u64,
        /// Value or error.
        result: Result<Value, RpcError>,
    },
    /// A server push.
    Push(Push),
    /// An image fetched and decoded for [`Client::fetch`].
    Image {
        /// The key passed to `fetch`.
        key: String,
        /// The decoded image, or why not.
        result: Result<crate::media::Decoded, String>,
    },
}

enum Command {
    Request(Request),
    Fetch { key: String, path: String },
}

/// Handle used by the UI thread.
#[derive(Clone)]
pub struct Client {
    tx: tmpsc::UnboundedSender<Command>,
    next_id: Arc<AtomicU64>,
}

impl Client {
    /// Start the network thread. `wake` is called after every event.
    pub fn start(cfg: ClientConfig, events: mpsc::Sender<NetEvent>, wake: impl Fn() + Send + Sync + 'static) -> Client {
        let (tx, rx) = tmpsc::unbounded_channel();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        std::thread::Builder::new()
            .name("bathys-net".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(rt) => rt,
                    Err(e) => {
                        let _ = events.send(NetEvent::Disconnected(format!("cannot start the network runtime: {e}")));
                        return;
                    }
                };
                rt.block_on(run(cfg, rx, events, wake));
            })
            .expect("spawn network thread");
        Client { tx, next_id: Arc::new(AtomicU64::new(1)) }
    }

    /// Send `{id, op, p}`; the answer arrives as [`NetEvent::Response`] with the returned id.
    /// Without a connection the answer is an immediate `ENET` error.
    pub fn request(&self, op: &str, p: Value) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.tx.send(Command::Request(Request { id, op: op.to_owned(), p }));
        id
    }

    /// Fetch and decode an image at `path` (`/plugin-assets/...` or `/media/...`).
    pub fn fetch(&self, key: String, path: String) {
        let _ = self.tx.send(Command::Fetch { key, path });
    }
}

struct Shared {
    events: mpsc::Sender<NetEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn emit(&self, e: NetEvent) {
        let _ = self.events.send(e);
        (self.wake)();
    }
}

async fn run(
    cfg: ClientConfig,
    mut rx: tmpsc::UnboundedReceiver<Command>,
    events: mpsc::Sender<NetEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    let shared = Arc::new(Shared { events, wake });
    let fetch_limit = Arc::new(Semaphore::new(FETCH_CONCURRENCY));
    let mut backoff = Duration::from_millis(250);
    loop {
        match session(&cfg, &mut rx, &shared, &fetch_limit).await {
            SessionEnd::Closed => return,
            SessionEnd::Lost(why, was_connected) => {
                shared.emit(NetEvent::Disconnected(why));
                if was_connected {
                    backoff = Duration::from_millis(250);
                }
            }
        }
        // While waiting, answer requests at once so the UI never hangs on a spinner.
        let sleep = tokio::time::sleep(backoff);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                _ = &mut sleep => break,
                cmd = rx.recv() => match cmd {
                    None => return,
                    Some(Command::Request(r)) => shared.emit(NetEvent::Response { id: r.id, result: Err(not_connected()) }),
                    Some(Command::Fetch { key, path }) => spawn_fetch(&cfg, &shared, &fetch_limit, key, path),
                }
            }
        }
        backoff = (backoff * 2).min(Duration::from_secs(4));
    }
}

fn not_connected() -> RpcError {
    RpcError::new(ErrorCode::Enet, "not connected to Bathysphere (hostd)")
}

enum SessionEnd {
    Closed,
    Lost(String, bool),
}

async fn session(
    cfg: &ClientConfig,
    rx: &mut tmpsc::UnboundedReceiver<Command>,
    shared: &Arc<Shared>,
    fetch_limit: &Arc<Semaphore>,
) -> SessionEnd {
    let stream = match UnixStream::connect(&cfg.socket).await {
        Ok(s) => s,
        Err(e) => return SessionEnd::Lost(format!("cannot connect to {}: {e}", cfg.socket.display()), false),
    };
    let req = match "ws://localhost/api/ws".into_client_request() {
        Ok(r) => r,
        Err(e) => return SessionEnd::Lost(e.to_string(), false),
    };
    let (mut ws, _) = match tokio_tungstenite::client_async(req, stream).await {
        Ok(x) => x,
        Err(e) => return SessionEnd::Lost(format!("WebSocket handshake failed: {e}"), false),
    };
    let hello = HelloParams { client: cfg.kind, version: cfg.version.clone(), home_appid: cfg.home_appid };
    let hello = Request { id: HELLO_ID, op: "hello".into(), p: serde_json::to_value(&hello).unwrap_or_default() };
    if let Err(e) = ws.send(Message::Text(serde_json::to_string(&hello).unwrap_or_default().into())).await {
        return SessionEnd::Lost(format!("sending hello failed: {e}"), false);
    }
    let mut connected = false;
    let mut pending: HashSet<u64> = HashSet::new();
    let lost = |why: String, connected: bool, pending: &HashSet<u64>| {
        for id in pending {
            shared.emit(NetEvent::Response { id: *id, result: Err(not_connected()) });
        }
        SessionEnd::Lost(why, connected)
    };
    let mut ping = tokio::time::interval(Duration::from_secs(15));
    ping.tick().await;
    loop {
        tokio::select! {
            msg = ws.next() => {
                let msg = match msg {
                    None => return lost("hostd closed the connection".into(), connected, &pending),
                    Some(Err(e)) => return lost(format!("connection error: {e}"), connected, &pending),
                    Some(Ok(m)) => m,
                };
                let text = match msg {
                    Message::Text(t) => t.to_string(),
                    Message::Binary(b) => String::from_utf8_lossy(&b).into_owned(),
                    Message::Close(_) => return lost("hostd closed the connection".into(), connected, &pending),
                    _ => continue,
                };
                match serde_json::from_str::<ServerMessage>(&text) {
                    Ok(ServerMessage::Response(r)) if r.id == HELLO_ID && !connected => match r.outcome {
                        Outcome::Ok(v) => match serde_json::from_value::<HelloResult>(v) {
                            Ok(h) => {
                                connected = true;
                                shared.emit(NetEvent::Connected(h));
                            }
                            Err(e) => return lost(format!("bad hello result: {e}"), false, &pending),
                        },
                        Outcome::Err(e) => return lost(format!("hello refused: {} {}", e.code, e.message), false, &pending),
                    },
                    Ok(ServerMessage::Response(r)) => {
                        pending.remove(&r.id);
                        let result = match r.outcome {
                            Outcome::Ok(v) => Ok(v),
                            Outcome::Err(e) => Err(e),
                        };
                        shared.emit(NetEvent::Response { id: r.id, result });
                    }
                    Ok(ServerMessage::Push(p)) => shared.emit(NetEvent::Push(p)),
                    Err(e) => tracing::warn!("ignoring malformed message from hostd: {e}"),
                }
            }
            cmd = rx.recv() => match cmd {
                None => return SessionEnd::Closed,
                Some(Command::Request(r)) => {
                    if !connected {
                        shared.emit(NetEvent::Response { id: r.id, result: Err(not_connected()) });
                        continue;
                    }
                    let id = r.id;
                    let text = serde_json::to_string(&r).unwrap_or_default();
                    if let Err(e) = ws.send(Message::Text(text.into())).await {
                        shared.emit(NetEvent::Response { id, result: Err(not_connected()) });
                        return lost(format!("send failed: {e}"), connected, &pending);
                    }
                    pending.insert(id);
                }
                Some(Command::Fetch { key, path }) => spawn_fetch(cfg, shared, fetch_limit, key, path),
            },
            _ = ping.tick() => {
                if ws.send(Message::Ping(Vec::new().into())).await.is_err() {
                    return lost("connection lost".into(), connected, &pending);
                }
            }
        }
    }
}

fn spawn_fetch(cfg: &ClientConfig, shared: &Arc<Shared>, limit: &Arc<Semaphore>, key: String, path: String) {
    let socket = cfg.socket.clone();
    let shared = shared.clone();
    let limit = limit.clone();
    tokio::spawn(async move {
        let _permit = limit.acquire_owned().await;
        let result =
            match tokio::time::timeout(Duration::from_secs(20), http_get(&socket, &path, MAX_FETCH_BYTES)).await {
                Err(_) => Err("timed out".to_owned()),
                Ok(Err(e)) => Err(e),
                Ok(Ok((200, body))) => tokio::task::spawn_blocking(move || crate::media::decode(&body))
                    .await
                    .unwrap_or_else(|e| Err(format!("decoder failed: {e}"))),
                Ok(Ok((status, _))) => Err(format!("HTTP {status}")),
            };
        shared.emit(NetEvent::Image { key, result });
    });
}

/// `GET path` over the unix socket with `Connection: close`; returns the status and the body
/// (`Content-Length`, chunked, or until EOF), at most `max` bytes.
pub async fn http_get(socket: &std::path::Path, path: &str, max: usize) -> Result<(u16, Vec<u8>), String> {
    if !path.starts_with('/') || path.bytes().any(|b| b <= b' ' || b == 0x7f) {
        return Err("bad request path".into());
    }
    let mut s = UnixStream::connect(socket).await.map_err(|e| format!("connect: {e}"))?;
    let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nAccept: image/*\r\n\r\n");
    s.write_all(req.as_bytes()).await.map_err(|e| format!("write: {e}"))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        let n = s.read(&mut chunk).await.map_err(|e| format!("read: {e}"))?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > max + 64 * 1024 {
            return Err("response too large".into());
        }
    }
    parse_http_response(&buf, max)
}

/// Parse a complete HTTP/1.1 response (status line, headers, body).
pub fn parse_http_response(buf: &[u8], max: usize) -> Result<(u16, Vec<u8>), String> {
    let end = buf.windows(4).position(|w| w == b"\r\n\r\n").ok_or("no header end")?;
    let head = std::str::from_utf8(&buf[..end]).map_err(|_| "header is not UTF-8")?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().ok_or("empty response")?;
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or_default();
    if !version.starts_with("HTTP/1.") {
        return Err(format!("not HTTP/1.x: {version}"));
    }
    let status: u16 = parts.next().and_then(|s| s.parse().ok()).ok_or("bad status")?;
    let mut length = None;
    let mut chunked = false;
    for l in lines {
        let Some((k, v)) = l.split_once(':') else { continue };
        let v = v.trim();
        if k.eq_ignore_ascii_case("content-length") {
            length = Some(v.parse::<usize>().map_err(|_| "bad Content-Length")?);
        } else if k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked") {
            chunked = true;
        }
    }
    let body = &buf[end + 4..];
    let body = if chunked {
        dechunk(body, max)?
    } else if let Some(n) = length {
        if n > max {
            return Err("body too large".into());
        }
        body.get(..n).ok_or("truncated body")?.to_vec()
    } else {
        if body.len() > max {
            return Err("body too large".into());
        }
        body.to_vec()
    };
    Ok((status, body))
}

fn dechunk(mut b: &[u8], max: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let eol = b.windows(2).position(|w| w == b"\r\n").ok_or("bad chunk")?;
        let size_s = std::str::from_utf8(&b[..eol]).map_err(|_| "bad chunk size")?;
        let size_s = size_s.split(';').next().unwrap_or_default().trim();
        let size = usize::from_str_radix(size_s, 16).map_err(|_| "bad chunk size")?;
        b = &b[eol + 2..];
        if size == 0 {
            return Ok(out);
        }
        if out.len() + size > max {
            return Err("body too large".into());
        }
        out.extend_from_slice(b.get(..size).ok_or("truncated chunk")?);
        b = b.get(size + 2..).ok_or("truncated chunk")?;
    }
}

/// Percent-encode a query value (everything outside unreserved characters).
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Percent-encode a path, keeping `/`.
pub fn percent_encode_path(s: &str) -> String {
    s.split('/').map(percent_encode).collect::<Vec<_>>().join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_content_length_and_chunked() {
        let r = b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 5\r\n\r\nhelloXX";
        assert_eq!(parse_http_response(r, 100).unwrap(), (200, b"hello".to_vec()));
        let r = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2;x=y\r\nde\r\n0\r\n\r\n";
        assert_eq!(parse_http_response(r, 100).unwrap(), (200, b"abcde".to_vec()));
        let r = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
        assert_eq!(parse_http_response(r, 100).unwrap().0, 404);
        assert!(parse_http_response(b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\nabc", 100).is_err());
        assert!(parse_http_response(b"SSH-2.0\r\n\r\n", 100).is_err());
        assert!(parse_http_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n", 100).is_err());
    }

    #[test]
    fn percent_encoding() {
        assert_eq!(percent_encode("https://a.b/c?d=1&e"), "https%3A%2F%2Fa.b%2Fc%3Fd%3D1%26e");
        assert_eq!(percent_encode_path("assets/icon 1.png"), "assets/icon%201.png");
    }
}
