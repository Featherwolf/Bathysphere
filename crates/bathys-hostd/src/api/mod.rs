// SPDX-License-Identifier: GPL-2.0-or-later
//! M4 API: the hostd HTTP + WebSocket API (§8).
//!
//! **Owner: M4.** The [`ApiServer`] trait is the contract (only [`crate::Host`] and health use
//! it); everything in `src/api/` is M4's.
//!
//! - [`server`]: the component: `run/token` (32 random bytes hex, 0600, new each start),
//!   `hostd.sock` (0600 in the 0700 run directory; a stale socket is replaced, any other file
//!   there refuses to start; the peer's uid must be hostd's, [`auth::peer_allowed`]), and the
//!   background tasks below.
//! - [`tcp`]: `127.0.0.1:33771` (HTTP, the web UI) while `web.enabled` or `remote.enabled`,
//!   and `0.0.0.0:33772` (HTTPS, TLS 1.3, [`tls`]) while `remote.enabled`, each closed within
//!   1 s after its setting turns off, with their connections.
//! - [`http`]: one router for every listener: `/api/ws` (the WebSocket), `/` and `/app/*`
//!   ([`statics`]), `/plugin-assets/<id>/<path>` and `/media/<id>?u=…` (re-encoded images
//!   only). On TCP: [`auth`] (token, cookie, device tokens), `Host`/`Origin` rules,
//!   `Cross-Origin-Resource-Policy: same-origin` on every response, no CORS headers ever, the
//!   LAN path allowlist.
//! - [`session`]: one task per WebSocket, a bounded outbound queue as the connection's
//!   [`crate::clients::ClientSink`], at most [`session::MAX_IN_FLIGHT`] requests in flight.
//! - [`ops`]: `hello` first, then `api::check_access`, strict params and every §8.2 op.
//! - [`pushes`]: the pushes M4 owns from bus events (`plugins.changed`, `health.changed`,
//!   `hardware.changed`); `consent.request` comes from the registry, `overlay.visibility` from
//!   [`overlay`].
//! - [`pairing`]: remote pairing and device tokens (§8.5); [`doctor`]: `doctor.*` runs.
//!
//! Tests: unit tests in each file; integration tests in `tests/api_*.rs` through the harness
//! (unix socket) and real TCP/TLS clients.

pub mod auth;
pub mod doctor;
pub mod http;
pub mod ops;
pub mod overlay;
pub mod pairing;
pub mod pushes;
pub mod server;
pub mod session;
pub mod statics;
pub mod tcp;
pub mod tls;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

use bathys_proto::paths::Paths;

use crate::ctx::HostCtx;
use crate::Component;

/// M4 API configuration.
#[derive(Debug, Clone)]
pub struct ApiConfig {
    /// The unix socket (`$XDG_RUNTIME_DIR/bathysphere/hostd.sock`).
    pub socket_path: PathBuf,
    /// The web UI listener (`127.0.0.1:33771`; tests use port 0).
    pub loopback_addr: SocketAddr,
    /// The remote listener (`0.0.0.0:33772`, HTTPS; tests use `127.0.0.1:0`).
    pub lan_addr: SocketAddr,
    /// The overlay process and chord.
    pub overlay: Arc<dyn overlay::OverlayBackend>,
    /// The device probes behind `doctor.*`.
    pub doctor: Arc<dyn doctor::DoctorBackend>,
    /// How long an unpaired LAN session may stay open ([`server::UNPAIRED_SESSION_TTL`]).
    pub unpaired_session_ttl: std::time::Duration,
}

impl ApiConfig {
    /// Production.
    pub fn production(paths: &Paths) -> ApiConfig {
        ApiConfig {
            socket_path: paths.socket_path(),
            loopback_addr: bathys_proto::paths::local_addr(),
            lan_addr: bathys_proto::paths::remote_addr(),
            overlay: Arc::new(overlay::SystemOverlay::new(paths)),
            doctor: Arc::new(doctor::SystemDoctor::new(paths)),
            unpaired_session_ttl: server::UNPAIRED_SESSION_TTL,
        }
    }

    /// Tests: the same layout under `BATHYS_HOME`, ephemeral loopback ports, a recording overlay
    /// and a doctor that probes an empty fake system.
    pub fn fake(paths: &Paths) -> ApiConfig {
        ApiConfig {
            socket_path: paths.socket_path(),
            loopback_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            lan_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            overlay: Arc::new(overlay::FakeOverlay::default()),
            doctor: Arc::new(doctor::FakeDoctor::default()),
            unpaired_session_ttl: server::UNPAIRED_SESSION_TTL,
        }
    }
}

/// The API server contract.
#[async_trait]
pub trait ApiServer: Component {
    /// The unix socket path (listening once [`Component::start`] returned).
    fn socket_path(&self) -> PathBuf;

    /// Is a TCP listener bound now (`health.web.bound`)?
    fn tcp_bound(&self) -> bool;

    /// The bound web UI listener, if any.
    fn loopback_addr(&self) -> Option<SocketAddr> {
        None
    }

    /// The bound remote (LAN) listener, if any.
    fn lan_addr(&self) -> Option<SocketAddr> {
        None
    }
}

/// Build M4's API server.
pub fn build(ctx: &HostCtx, config: ApiConfig) -> Arc<dyn ApiServer> {
    Arc::new(server::HostApi::new(ctx.clone(), config))
}
