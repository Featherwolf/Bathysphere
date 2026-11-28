// SPDX-License-Identifier: GPL-2.0-or-later
//! The TCP listeners (§2, §4 "Web UI", §8.1, §8.5). Owner: M4.
//!
//! - `127.0.0.1:33771` (plain HTTP on loopback, the web UI) is bound while `web.enabled` or
//!   `remote.enabled` is on; `0.0.0.0:33772` (HTTPS, TLS 1.3 only) while `remote.enabled` is
//!   on. Each is closed, with every connection it accepted, within 1 s after its settings turn
//!   off: setting changes are acted on at once and a 500 ms reconcile tick catches anything a
//!   lagging subscriber missed.
//! - A bind failure (port in use) is logged, health shows the listener unbound, and the bind is
//!   retried after [`BIND_RETRY`].
//! - At most [`MAX_TCP_CONNECTIONS`] connections per listener; a TLS handshake must finish
//!   within [`TLS_HANDSHAKE_TIMEOUT`].
//! - Paired devices whose token went unused for 30 days are dropped once a minute.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinSet;
use tokio::time::Instant;
use tokio_rustls::TlsAcceptor;

use super::auth::host_for;
use super::http::Via;
use super::server::{serve_http, ApiState};
use crate::events::{Event, Received};

/// Connections each TCP listener serves at a time.
pub const MAX_TCP_CONNECTIONS: usize = 64;
/// TLS handshakes on the LAN port must finish within this.
pub const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// A failed bind is retried after this.
pub const BIND_RETRY: Duration = Duration::from_secs(5);
/// Reconcile tick.
const TICK: Duration = Duration::from_millis(500);

#[derive(Debug)]
struct Bound {
    addr: SocketAddr,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

#[derive(Debug, Default)]
struct Slots {
    loopback: Option<Bound>,
    lan: Option<Bound>,
    retry_loopback: Option<Instant>,
    retry_lan: Option<Instant>,
}

impl Slots {
    fn pick(&mut self, lan: bool) -> (&mut Option<Bound>, &mut Option<Instant>) {
        if lan {
            (&mut self.lan, &mut self.retry_lan)
        } else {
            (&mut self.loopback, &mut self.retry_loopback)
        }
    }
}

/// The TCP listeners' state.
#[derive(Debug, Default)]
pub struct TcpState {
    slots: Mutex<Slots>,
}

impl TcpState {
    fn lock(&self) -> std::sync::MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The bound web UI listener.
    pub fn loopback(&self) -> Option<SocketAddr> {
        self.lock().loopback.as_ref().map(|b| b.addr)
    }

    /// The bound LAN listener.
    pub fn lan(&self) -> Option<SocketAddr> {
        self.lock().lan.as_ref().map(|b| b.addr)
    }
}

#[derive(Clone)]
enum Kind {
    Loopback { host: String },
    Lan { tls: TlsAcceptor },
}

async fn bind(state: &Arc<ApiState>, lan: bool) -> std::io::Result<Bound> {
    let (addr, tls) = if lan {
        let cert = state.lan_cert()?;
        let cfg = cert.server_config().map_err(std::io::Error::other)?;
        (state.cfg.lan_addr, Some(TlsAcceptor::from(cfg)))
    } else {
        (state.cfg.loopback_addr, None)
    };
    let listener = TcpListener::bind(addr).await?;
    let addr = listener.local_addr()?;
    let kind = match tls {
        Some(tls) => Kind::Lan { tls },
        None => Kind::Loopback { host: host_for(addr) },
    };
    let (stop, rx) = watch::channel(false);
    let task = tokio::spawn(accept_loop(state.clone(), listener, kind, rx));
    tracing::info!(%addr, lan, "TCP listener bound");
    Ok(Bound { addr, stop, task })
}

async fn unbind(b: Bound) {
    let _ = b.stop.send(true);
    let abort = b.task.abort_handle();
    if tokio::time::timeout(Duration::from_millis(800), b.task).await.is_err() {
        abort.abort();
    }
    tracing::info!(addr = %b.addr, "TCP listener closed");
}

/// Bind or close the listeners to match the settings. Returns whether anything changed.
async fn reconcile(state: &Arc<ApiState>) -> bool {
    let s = state.ctx.settings();
    let want_loopback = s.web.enabled || s.remote.enabled;
    let want_lan = s.remote.enabled;
    let mut changed = false;
    for lan in [false, true] {
        let want = if lan { want_lan } else { want_loopback };
        let (taken, try_bind) = {
            let mut slots = state.tcp.lock();
            let (slot, retry) = slots.pick(lan);
            match (want, slot.is_some()) {
                (false, true) => (slot.take(), false),
                (true, false) => {
                    let due = retry.is_none_or(|t| Instant::now() >= t);
                    (None, due)
                }
                (false, false) => {
                    *retry = None;
                    (None, false)
                }
                (true, true) => (None, false),
            }
        };
        if let Some(b) = taken {
            unbind(b).await;
            changed = true;
        }
        if try_bind {
            match bind(state, lan).await {
                Ok(b) => {
                    let mut slots = state.tcp.lock();
                    let (slot, retry) = slots.pick(lan);
                    *retry = None;
                    *slot = Some(b);
                    changed = true;
                }
                Err(e) => {
                    tracing::error!(error = %e, lan, "cannot bind the TCP listener; retrying later");
                    let mut slots = state.tcp.lock();
                    *slots.pick(lan).1 = Some(Instant::now() + BIND_RETRY);
                }
            }
        }
    }
    if changed {
        state.ctx.emit(Event::HealthChanged);
    }
    changed
}

/// Keep the listeners in line with the settings until `stop`, then close them.
pub async fn manage(state: Arc<ApiState>, mut stop: watch::Receiver<bool>) {
    let mut sub = state.ctx.subscribe("api-tcp");
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_expiry = Instant::now();
    reconcile(&state).await;
    loop {
        tokio::select! {
            e = sub.recv() => match e {
                Some(Received::Event(Event::SettingChanged { key })) if key.starts_with("web.") || key.starts_with("remote.") => {
                    reconcile(&state).await;
                }
                Some(Received::Lagged { .. }) => {
                    reconcile(&state).await;
                }
                Some(_) => {}
                None => break,
            },
            _ = tick.tick() => {
                reconcile(&state).await;
                if last_expiry.elapsed() >= Duration::from_secs(60) {
                    last_expiry = Instant::now();
                    for id in state.pairing.expire(state.ctx.now_ms()) {
                        state.drop_device(&id);
                    }
                }
            }
            _ = stop.changed() => break,
        }
    }
    let (a, b) = {
        let mut slots = state.tcp.lock();
        (slots.loopback.take(), slots.lan.take())
    };
    for x in [a, b].into_iter().flatten() {
        unbind(x).await;
    }
}

async fn accept_loop(state: Arc<ApiState>, listener: TcpListener, kind: Kind, mut stop: watch::Receiver<bool>) {
    let limit = Arc::new(Semaphore::new(MAX_TCP_CONNECTIONS));
    let mut conns = JoinSet::new();
    loop {
        tokio::select! {
            r = listener.accept() => match r {
                Ok((stream, _peer)) => {
                    let Ok(permit) = limit.clone().try_acquire_owned() else {
                        tracing::warn!("too many TCP connections; refusing one");
                        continue;
                    };
                    let (state, kind, stop) = (state.clone(), kind.clone(), stop.clone());
                    conns.spawn(async move {
                        serve_tcp(state, stream, kind, stop).await;
                        drop(permit);
                    });
                }
                Err(e) => {
                    tracing::warn!(error = %e, "TCP accept failed");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
            Some(_) = conns.join_next(), if !conns.is_empty() => {}
            _ = stop.changed() => break,
        }
    }
    drop(listener);
    // The listener is closed: end its connections too (web or remote access was turned off).
    conns.abort_all();
    while conns.join_next().await.is_some() {}
}

async fn serve_tcp(state: Arc<ApiState>, stream: TcpStream, kind: Kind, stop: watch::Receiver<bool>) {
    let _ = stream.set_nodelay(true);
    match kind {
        Kind::Loopback { host } => serve_http(state, stream, Via::Loopback { host }, stop).await,
        Kind::Lan { tls } => {
            let Ok(local) = stream.local_addr() else { return };
            match tokio::time::timeout(TLS_HANDSHAKE_TIMEOUT, tls.accept(stream)).await {
                Ok(Ok(s)) => serve_http(state, s, Via::Lan { host: host_for(local) }, stop).await,
                Ok(Err(e)) => tracing::debug!(error = %e, "TLS handshake failed"),
                Err(_) => tracing::debug!("TLS handshake timed out"),
            }
        }
    }
}
