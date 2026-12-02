// SPDX-License-Identifier: GPL-2.0-or-later
//! The API component: shared state, the token file, the unix-socket listener and the
//! background tasks (§8.1). Owner: M4.

use std::collections::{BTreeMap, VecDeque};
use std::convert::Infallible;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use http::HeaderValue;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::watch;
use tokio::task::JoinSet;

use super::auth::peer_allowed;
use super::doctor::Doctor;
use super::http::{route, Via};
use super::overlay::Overlay;
use super::pairing::Pairing;
use super::tcp::TcpState;
use super::tls::LanCert;
use super::{ApiConfig, ApiServer};
use crate::ctx::HostCtx;
use crate::types::ConnId;
use crate::util::random;
use crate::{Component, StartError};

/// Largest WebSocket message a client may send (requests are small; 1 MiB like §5.2 lines).
pub const MAX_CLIENT_MESSAGE_BYTES: usize = 1024 * 1024;

/// How long shutdown waits for the accept loops and sessions.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);

/// The window `copy.done` is counted in (§8.2: at most 4 per second per connection).
pub const COPY_DONE_WINDOW: Duration = Duration::from_secs(1);

/// A unix-socket client must send its request headers within this (TCP clients:
/// [`super::tcp::TCP_HEADER_TIMEOUT`]).
pub const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(15);

/// Unpaired LAN WebSocket sessions (they may only send `remote.pair.complete`) open at once.
/// Anyone on the LAN can open one without a credential, so they get a few of the LAN port's
/// [`super::tcp::MAX_TCP_CONNECTIONS`] slots, never all of them: paired phones still connect.
pub const MAX_UNPAIRED_SESSIONS: usize = 4;
/// An unpaired session is closed after this (a pairing code lives 2 minutes, §8.5; the phone
/// reconnects with its device token once paired).
pub const UNPAIRED_SESSION_TTL: Duration = Duration::from_millis(bathys_proto::api::PAIRING_CODE_TTL_MS);

#[derive(Debug)]
struct Tracked {
    kill: watch::Sender<bool>,
    device: Option<String>,
    /// Its `copy.done` requests in the last second (§8.2); dropped with the connection.
    copies: VecDeque<tokio::time::Instant>,
}

/// What every part of the API shares.
pub struct ApiState {
    /// The host context.
    pub ctx: HostCtx,
    /// Configuration.
    pub cfg: ApiConfig,
    token: RwLock<Option<String>>,
    /// Remote pairing and devices.
    pub pairing: Pairing,
    lan_cert: Mutex<Option<LanCert>>,
    /// The overlay.
    pub overlay: Arc<Overlay>,
    /// Doctor runs.
    pub doctor: Doctor,
    /// The web UI's `Content-Security-Policy`.
    pub csp: HeaderValue,
    conns: Mutex<BTreeMap<ConnId, Tracked>>,
    /// The TCP listeners.
    pub tcp: TcpState,
    /// Slots for unpaired LAN sessions ([`MAX_UNPAIRED_SESSIONS`]).
    pub unpaired: Arc<tokio::sync::Semaphore>,
    /// The connection whose op created each pending consent request (it gets
    /// `consent.resolved` even when it is not trusted, §8.2).
    consent_origins: Mutex<BTreeMap<String, ConnId>>,
}

impl std::fmt::Debug for ApiState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiState").field("socket", &self.cfg.socket_path).finish_non_exhaustive()
    }
}

impl ApiState {
    /// The run's token (`None` before start).
    pub fn token(&self) -> Option<String> {
        self.token.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// The LAN certificate, created on first use (§8.5).
    pub fn lan_cert(&self) -> std::io::Result<LanCert> {
        let mut c = self.lan_cert.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(c) = c.as_ref() {
            return Ok(c.clone());
        }
        let cert = LanCert::load_or_create(self.ctx.paths())?;
        *c = Some(cert.clone());
        Ok(cert)
    }

    /// Track a WebSocket session so it can be ended (device revoked, listener closed).
    pub fn track(&self, conn: ConnId, device: Option<String>, kill: watch::Sender<bool>) {
        let t = Tracked { kill, device, copies: VecDeque::new() };
        self.conns.lock().unwrap_or_else(|p| p.into_inner()).insert(conn, t);
    }

    /// Stop tracking a session (it closed): forget its connection-bound state (its
    /// `copy.done` window with it).
    pub fn untrack(&self, conn: ConnId) {
        self.conns.lock().unwrap_or_else(|p| p.into_inner()).remove(&conn);
    }

    /// Count one `copy.done` of `conn` at `now`: `ERATE` when the connection already sent
    /// [`bathys_proto::api::COPY_DONE_PER_SECOND`] in the second before `now` (a refused one
    /// does not count). The window lives in the tracked session, so a request that finishes
    /// after its session closed is refused like any request of a closed connection
    /// (`EINTERNAL`) and leaves nothing behind.
    pub fn take_copy_slot(&self, conn: ConnId, now: tokio::time::Instant) -> crate::types::RpcResult<()> {
        let mut all = self.conns.lock().unwrap_or_else(|p| p.into_inner());
        let Some(tracked) = all.get_mut(&conn) else {
            return Err(crate::types::rpc_err(crate::types::ErrorCode::Einternal, "connection is gone"));
        };
        let window = &mut tracked.copies;
        while window.front().is_some_and(|t| now.duration_since(*t) >= COPY_DONE_WINDOW) {
            window.pop_front();
        }
        if window.len() >= bathys_proto::api::COPY_DONE_PER_SECOND as usize {
            return Err(crate::types::rpc_err(
                crate::types::ErrorCode::Erate,
                format!("at most {} copy.done per second", bathys_proto::api::COPY_DONE_PER_SECOND),
            ));
        }
        window.push_back(now);
        Ok(())
    }

    /// Remember that `conn`'s op created consent request `consent_id`.
    pub fn note_consent_origin(&self, consent_id: &str, conn: ConnId) {
        let mut m = self.consent_origins.lock().unwrap_or_else(|p| p.into_inner());
        // Pending requests are few (one per plugin); keep the map small even if events are lost.
        if m.len() >= 256 {
            m.pop_first();
        }
        m.insert(consent_id.to_owned(), conn);
    }

    /// Forget and return the connection that created consent request `consent_id`.
    pub fn take_consent_origin(&self, consent_id: &str) -> Option<ConnId> {
        self.consent_origins.lock().unwrap_or_else(|p| p.into_inner()).remove(consent_id)
    }

    /// Connections that have `copy.done` state (tests: it is dropped on close).
    pub fn copy_windows(&self) -> usize {
        self.conns.lock().unwrap_or_else(|p| p.into_inner()).values().filter(|t| !t.copies.is_empty()).count()
    }

    /// A device is revoked or expired: end its connections.
    pub fn drop_device(&self, device_id: &str) {
        for t in self.conns.lock().unwrap_or_else(|p| p.into_inner()).values() {
            if t.device.as_deref() == Some(device_id) {
                let _ = t.kill.send(true);
            }
        }
    }
}

struct Running {
    stop: watch::Sender<bool>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

/// The API server.
pub struct HostApi {
    state: Arc<ApiState>,
    running: Mutex<Option<Running>>,
}

impl std::fmt::Debug for HostApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostApi").field("socket", &self.state.cfg.socket_path).finish()
    }
}

impl HostApi {
    /// An API server over `ctx`.
    pub fn new(ctx: HostCtx, config: ApiConfig) -> HostApi {
        let groups = crate::consent::load_media_groups(ctx.paths());
        let csp = HeaderValue::from_str(&bathys_proto::api::web_ui_csp(&groups))
            .unwrap_or_else(|_| HeaderValue::from_static("default-src 'none'"));
        let state = ApiState {
            pairing: Pairing::load(ctx.paths().state_dir.join("remote-devices.json")),
            overlay: Arc::new(Overlay::new(ctx.clone(), config.overlay.clone())),
            doctor: Doctor::new(ctx.clone(), config.doctor.clone()),
            token: RwLock::new(None),
            lan_cert: Mutex::new(None),
            csp,
            conns: Mutex::new(BTreeMap::new()),
            tcp: TcpState::default(),
            unpaired: Arc::new(tokio::sync::Semaphore::new(MAX_UNPAIRED_SESSIONS)),
            consent_origins: Mutex::new(BTreeMap::new()),
            cfg: config,
            ctx,
        };
        HostApi { state: Arc::new(state), running: Mutex::new(None) }
    }

    /// The shared state (tests).
    pub fn state(&self) -> &Arc<ApiState> {
        &self.state
    }
}

/// Make `path` free for a new socket: nothing there, or a stale socket of ours (nobody accepts
/// on it) is removed. A live socket means another hostd runs; anything else is refused.
async fn prepare_socket_path(path: &Path, uid: u32) -> Result<(), StartError> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(StartError::Io { what: "the socket path", source }),
    };
    let refuse = |message: String| StartError::Component { component: "api", message };
    if !meta.file_type().is_socket() || meta.uid() != uid {
        return Err(refuse(format!("{} exists and is not this user's socket; refusing to replace it", path.display())));
    }
    if UnixStream::connect(path).await.is_ok() {
        return Err(refuse(format!("another bathys-hostd is listening on {}", path.display())));
    }
    std::fs::remove_file(path).map_err(|source| StartError::Io { what: "the stale socket", source })
}

/// §2: `run/token`, 32 random bytes as hex, 0600, new each start.
fn write_token(path: &Path) -> Result<String, StartError> {
    let token = random::try_hex(bathys_proto::paths::TOKEN_BYTES)
        .map_err(|source| StartError::Io { what: "the token", source })?;
    crate::util::fs::write_atomic(path, format!("{token}\n").as_bytes(), bathys_proto::paths::SECRET_FILE_MODE)
        .map_err(|source| StartError::Io { what: "the token file", source })?;
    Ok(token)
}

#[async_trait]
impl Component for HostApi {
    async fn start(&self) -> Result<(), StartError> {
        let st = &self.state;
        let path = st.cfg.socket_path.clone();
        if let Some(dir) = path.parent() {
            crate::util::fs::ensure_private_dir(dir, st.ctx.uid())
                .map_err(|source| StartError::Io { what: "the run directory", source })?;
        }
        prepare_socket_path(&path, st.ctx.uid()).await?;
        let listener = UnixListener::bind(&path).map_err(|source| StartError::Io { what: "hostd.sock", source })?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(bathys_proto::paths::SECRET_FILE_MODE))
            .map_err(|source| StartError::Io { what: "hostd.sock", source })?;
        let token = match write_token(&st.ctx.paths().token_path()) {
            Ok(t) => t,
            Err(e) => {
                drop(listener);
                let _ = std::fs::remove_file(&path);
                return Err(e);
            }
        };
        *st.token.write().unwrap_or_else(|p| p.into_inner()) = Some(token);
        // Expired device tokens are dropped at start.
        st.pairing.expire(st.ctx.now_ms());
        let (stop, stop_rx) = watch::channel(false);
        let tasks = vec![
            tokio::spawn(unix_accept_loop(st.clone(), listener, stop_rx.clone())),
            tokio::spawn(super::tcp::manage(st.clone(), stop_rx.clone())),
            tokio::spawn(super::pushes::run(st.clone(), stop_rx.clone())),
            tokio::spawn(st.overlay.clone().run_chord(stop_rx)),
        ];
        *self.running.lock().unwrap_or_else(|p| p.into_inner()) = Some(Running { stop, tasks });
        tracing::info!(socket = %path.display(), "API listening");
        Ok(())
    }

    async fn shutdown(&self) {
        let running = self.running.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(r) = running {
            let _ = r.stop.send(true);
            for t in r.tasks {
                let abort = t.abort_handle();
                if tokio::time::timeout(SHUTDOWN_WAIT, t).await.is_err() {
                    tracing::warn!("an API task did not stop in time");
                    abort.abort();
                }
            }
        }
        self.state.overlay.shutdown();
        let _ = std::fs::remove_file(&self.state.cfg.socket_path);
        let _ = std::fs::remove_file(self.state.ctx.paths().token_path());
    }
}

#[async_trait]
impl ApiServer for HostApi {
    fn socket_path(&self) -> PathBuf {
        self.state.cfg.socket_path.clone()
    }

    fn tcp_bound(&self) -> bool {
        self.state.tcp.loopback().is_some()
    }

    fn loopback_addr(&self) -> Option<std::net::SocketAddr> {
        self.state.tcp.loopback()
    }

    fn lan_addr(&self) -> Option<std::net::SocketAddr> {
        self.state.tcp.lan()
    }
}

async fn unix_accept_loop(state: Arc<ApiState>, listener: UnixListener, mut stop: watch::Receiver<bool>) {
    let mut conns = JoinSet::new();
    loop {
        tokio::select! {
            r = listener.accept() => match r {
                Ok((stream, _)) => {
                    // §8.1: peer credentials must match hostd's uid; anything else is dropped
                    // before a byte is read.
                    match stream.peer_cred() {
                        Ok(c) if peer_allowed(c.uid(), state.ctx.uid()) => {
                            let via = Via::Unix { uid: c.uid(), pid: c.pid() };
                            conns.spawn(serve_http(state.clone(), stream, via, stop.clone()));
                        }
                        Ok(c) => tracing::warn!(peer_uid = c.uid(), "refused a unix-socket client of another uid"),
                        Err(e) => tracing::warn!(error = %e, "refused a unix-socket client without peer credentials"),
                    }
                }
                Err(e) => {
                    tracing::error!(error = %e, "accept failed");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
            Some(_) = conns.join_next(), if !conns.is_empty() => {}
            _ = stop.changed() => break,
        }
    }
    drop(listener);
    let _ = tokio::time::timeout(SHUTDOWN_WAIT, async { while conns.join_next().await.is_some() {} }).await;
    conns.abort_all();
}

/// Serve HTTP/1.1 (with the WebSocket upgrade) on one accepted connection until it ends or
/// `stop` fires.
pub(super) async fn serve_http<I>(state: Arc<ApiState>, io: I, via: Via, stop: watch::Receiver<bool>)
where
    I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let header_timeout =
        if matches!(via, Via::Unix { .. }) { HEADER_READ_TIMEOUT } else { super::tcp::TCP_HEADER_TIMEOUT };
    let svc_stop = stop.clone();
    let service = service_fn(move |req: hyper::Request<Incoming>| {
        let state = state.clone();
        let via = via.clone();
        let stop = svc_stop.clone();
        async move { Ok::<_, Infallible>(route(state, via, stop, req).await) }
    });
    let conn = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(header_timeout)
        .max_buf_size(64 * 1024)
        .serve_connection(TokioIo::new(io), service)
        .with_upgrades();
    let mut stop = stop;
    tokio::select! {
        r = conn => if let Err(e) = r { tracing::debug!(error = %e, "API connection ended with an error") },
        _ = stop.changed() => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn copy_done_allows_four_per_second_per_connection_and_forgets_closed_ones() {
        let d = tempfile::tempdir().unwrap();
        let ctx = crate::testing::ctx(d.path());
        let cfg = super::super::ApiConfig::fake(ctx.paths());
        let api = HostApi::new(ctx, cfg);
        let st = api.state();
        let (a, b) = (ConnId(1), ConnId(2));
        st.track(a, None, watch::channel(false).0);
        st.track(b, None, watch::channel(false).0);
        let t0 = tokio::time::Instant::now();
        for i in 0..bathys_proto::api::COPY_DONE_PER_SECOND {
            st.take_copy_slot(a, t0 + Duration::from_millis(u64::from(i) * 100)).unwrap();
        }
        let e = st.take_copy_slot(a, t0 + Duration::from_millis(900)).unwrap_err();
        assert_eq!(e.code, crate::types::ErrorCode::Erate);
        // Another connection has its own window.
        st.take_copy_slot(b, t0 + Duration::from_millis(900)).unwrap();
        // Any 1 s window: at t0 + 1 s the first copy has left it, the second has not.
        st.take_copy_slot(a, t0 + Duration::from_millis(1000)).unwrap();
        assert!(st.take_copy_slot(a, t0 + Duration::from_millis(1050)).is_err());
        assert_eq!(st.copy_windows(), 2);
        st.untrack(a);
        st.untrack(b);
        assert_eq!(st.copy_windows(), 0);
    }

    /// A `copy.done` still in flight when its session closes (the session untracks the
    /// connection while the spawned request runs on another worker) leaves no window behind:
    /// windows live and die with the tracked connection.
    #[tokio::test]
    async fn a_copy_done_finishing_after_its_session_closed_leaves_no_window() {
        let d = tempfile::tempdir().unwrap();
        let ctx = crate::testing::ctx(d.path());
        let cfg = super::super::ApiConfig::fake(ctx.paths());
        let api = HostApi::new(ctx, cfg);
        let st = api.state();
        let a = ConnId(7);
        st.track(a, None, watch::channel(false).0);
        let t0 = tokio::time::Instant::now();
        st.take_copy_slot(a, t0).unwrap();
        st.untrack(a);
        assert_eq!(st.copy_windows(), 0);
        // The late request of the closed connection.
        let late = st.take_copy_slot(a, t0 + Duration::from_millis(5));
        assert_eq!(st.copy_windows(), 0, "no window for a closed connection ({late:?})");
        assert_eq!(late.unwrap_err().code, crate::types::ErrorCode::Einternal);
    }
}
