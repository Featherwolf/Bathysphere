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
//!   within [`TLS_HANDSHAKE_TIMEOUT`]; request headers within [`TCP_HEADER_TIMEOUT`] (also on
//!   an idle kept-alive connection), else the connection is closed.
//! - At most [`MAX_UNAUTHENTICATED_PER_PEER`] connections of one peer at a time that have not
//!   yet made an authenticated request (§8.1): per peer uid on the loopback port (the owner of
//!   the far end in `/proc/net/tcp*`; an unknown owner counts as one more peer), per peer
//!   address on the LAN port. A further one is closed at accept, so other uids, which have no
//!   token, cannot fill the listener's slots.
//! - Paired devices whose token went unused for 30 days are dropped once a minute.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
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
/// A TCP client must send each request's headers within this; an idle kept-alive connection
/// is closed after it.
pub const TCP_HEADER_TIMEOUT: Duration = Duration::from_secs(5);
/// Connections one peer (a uid on the loopback port, an address on the LAN port) may hold before
/// it has made an authenticated request.
pub const MAX_UNAUTHENTICATED_PER_PEER: usize = 8;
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

/// Whose connection it is, for [`MAX_UNAUTHENTICATED_PER_PEER`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PeerKey {
    /// A loopback peer's uid.
    Uid(u32),
    /// A loopback peer whose socket was not found.
    Unknown,
    /// A LAN peer's address.
    Addr(IpAddr),
}

/// Unauthenticated connections per peer of one listener.
#[derive(Debug, Default)]
pub struct Unauthenticated {
    counts: Mutex<HashMap<PeerKey, usize>>,
}

impl Unauthenticated {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<PeerKey, usize>> {
        self.counts.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A slot for a new connection of `key`, or `None` when it already holds
    /// [`MAX_UNAUTHENTICATED_PER_PEER`].
    pub fn take(self: &Arc<Self>, key: PeerKey) -> Option<Arc<UnauthSlot>> {
        let mut m = self.lock();
        let n = m.entry(key.clone()).or_default();
        if *n >= MAX_UNAUTHENTICATED_PER_PEER {
            return None;
        }
        *n += 1;
        Some(Arc::new(UnauthSlot { owner: self.clone(), key, held: AtomicBool::new(true) }))
    }

    /// Unauthenticated connections `key` holds.
    pub fn count(&self, key: &PeerKey) -> usize {
        self.lock().get(key).copied().unwrap_or(0)
    }

    fn release(&self, key: &PeerKey) {
        let mut m = self.lock();
        if let Some(n) = m.get_mut(key) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                m.remove(key);
            }
        }
    }
}

/// One connection's place in [`Unauthenticated`]: given back when the connection makes an
/// authenticated request or closes.
#[derive(Debug)]
pub struct UnauthSlot {
    owner: Arc<Unauthenticated>,
    key: PeerKey,
    held: AtomicBool,
}

impl UnauthSlot {
    /// The connection made an authenticated request: it no longer counts.
    pub fn authenticated(&self) {
        if self.held.swap(false, Ordering::AcqRel) {
            self.owner.release(&self.key);
        }
    }
}

impl Drop for UnauthSlot {
    fn drop(&mut self) {
        self.authenticated();
    }
}

fn parse_proc_addr(field: &str) -> Option<SocketAddr> {
    let (addr, port) = field.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let ip = match addr.len() {
        8 => IpAddr::from(u32::from_str_radix(addr, 16).ok()?.to_le_bytes()),
        32 => {
            let mut b = [0u8; 16];
            for i in 0..4 {
                let w = u32::from_str_radix(&addr[i * 8..i * 8 + 8], 16).ok()?;
                b[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
            }
            IpAddr::from(b)
        }
        _ => return None,
    };
    Some(SocketAddr::new(ip.to_canonical(), port))
}

/// The uid owning the far end of a loopback connection in one `/proc/net/tcp*` text: the socket
/// whose local address is `peer` and whose remote address is `ours`.
pub fn peer_uid_in(text: &str, ours: SocketAddr, peer: SocketAddr) -> Option<u32> {
    let canon = |a: SocketAddr| SocketAddr::new(a.ip().to_canonical(), a.port());
    let (ours, peer) = (canon(ours), canon(peer));
    text.lines().skip(1).find_map(|line| {
        let f: Vec<&str> = line.split_whitespace().collect();
        (f.len() >= 8 && parse_proc_addr(f[1]) == Some(peer) && parse_proc_addr(f[2]) == Some(ours))
            .then(|| f[7].parse().ok())
            .flatten()
    })
}

/// [`peer_uid_in`] over `<proc_root>/net/tcp` and `tcp6`.
pub fn peer_uid(proc_root: &Path, ours: SocketAddr, peer: SocketAddr) -> Option<u32> {
    ["net/tcp", "net/tcp6"]
        .iter()
        .filter_map(|f| std::fs::read_to_string(proc_root.join(f)).ok())
        .find_map(|t| peer_uid_in(&t, ours, peer))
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
    let unauth = Arc::new(Unauthenticated::default());
    let mut conns = JoinSet::new();
    loop {
        tokio::select! {
            r = listener.accept() => match r {
                Ok((stream, peer)) => {
                    let Ok(permit) = limit.clone().try_acquire_owned() else {
                        tracing::warn!("too many TCP connections; refusing one");
                        continue;
                    };
                    let key = match &kind {
                        Kind::Loopback { .. } => match stream.local_addr() {
                            Ok(ours) => peer_uid(Path::new("/proc"), ours, peer).map_or(PeerKey::Unknown, PeerKey::Uid),
                            Err(_) => PeerKey::Unknown,
                        },
                        Kind::Lan { .. } => PeerKey::Addr(peer.ip().to_canonical()),
                    };
                    let Some(slot) = unauth.take(key.clone()) else {
                        tracing::warn!(?key, "too many unauthenticated TCP connections from one peer; refusing one");
                        continue;
                    };
                    let (state, kind, stop) = (state.clone(), kind.clone(), stop.clone());
                    conns.spawn(async move {
                        serve_tcp(state, stream, kind, slot, stop).await;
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

async fn serve_tcp(
    state: Arc<ApiState>,
    stream: TcpStream,
    kind: Kind,
    slot: Arc<UnauthSlot>,
    stop: watch::Receiver<bool>,
) {
    let _ = stream.set_nodelay(true);
    match kind {
        Kind::Loopback { host } => serve_http(state, stream, Via::Loopback { host, slot: Some(slot) }, stop).await,
        Kind::Lan { tls } => {
            let Ok(local) = stream.local_addr() else { return };
            match tokio::time::timeout(TLS_HANDSHAKE_TIMEOUT, tls.accept(stream)).await {
                Ok(Ok(s)) => serve_http(state, s, Via::Lan { host: host_for(local), slot: Some(slot) }, stop).await,
                Ok(Err(e)) => tracing::debug!(error = %e, "TLS handshake failed"),
                Err(_) => tracing::debug!("TLS handshake timed out"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unauthenticated_slots_per_peer() {
        let u = Arc::new(Unauthenticated::default());
        let a = PeerKey::Uid(1001);
        let slots: Vec<_> = (0..MAX_UNAUTHENTICATED_PER_PEER).map(|_| u.take(a.clone()).unwrap()).collect();
        assert!(u.take(a.clone()).is_none(), "the 9th is refused");
        assert!(u.take(PeerKey::Uid(1000)).is_some(), "another peer is not affected");
        slots[0].authenticated();
        slots[0].authenticated();
        assert_eq!(u.count(&a), MAX_UNAUTHENTICATED_PER_PEER - 1, "released once");
        let extra = u.take(a.clone()).unwrap();
        drop(slots);
        assert_eq!(u.count(&a), 1);
        drop(extra);
        assert_eq!(u.count(&a), 0);
    }

    #[test]
    fn the_far_end_of_a_loopback_connection_names_its_uid() {
        // hostd's socket 127.0.0.1:33771 <- 127.0.0.1:40000; the peer's socket is the reverse.
        let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:83AB 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 11 1 0 100 0 0 10 0
   1: 0100007F:83AB 0100007F:9C40 01 00000000:00000000 00:00000000 00000000  1000        0 12 1 0 100 0 0 10 0
   2: 0100007F:9C40 0100007F:83AB 01 00000000:00000000 00:00000000 00000000  1001        0 13 1 0 100 0 0 10 0
";
        let ours: SocketAddr = "127.0.0.1:33707".parse().unwrap();
        let peer: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        assert_eq!(peer_uid_in(tcp, ours, peer), Some(1001));
        assert_eq!(peer_uid_in(tcp, ours, "127.0.0.1:40001".parse().unwrap()), None);
        // IPv4-mapped addresses compare as IPv4.
        let mapped: SocketAddr = "[::ffff:127.0.0.1]:40000".parse().unwrap();
        assert_eq!(peer_uid_in(tcp, ours, mapped), Some(1001));
    }

    #[test]
    fn this_process_owns_its_own_loopback_connections() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let c = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (s, peer) = l.accept().unwrap();
        let uid = rustix::process::getuid().as_raw();
        assert_eq!(peer_uid(Path::new("/proc"), s.local_addr().unwrap(), peer), Some(uid));
        drop(c);
    }
}
