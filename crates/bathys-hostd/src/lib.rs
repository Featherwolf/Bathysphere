// SPDX-License-Identifier: GPL-2.0-or-later
//! Bathysphere host daemon (SPEC §4): the library behind the `bathys-hostd` binary.
//!
//! [`Host::start`] builds a [`HostCtx`], wires the [`Services`] table, starts every component
//! and returns a [`HostHandle`]; [`HostHandle::shutdown`] stops them in reverse order. The
//! integration harness (`tests/harness`) runs exactly this in-process with `BATHYS_HOME` and
//! fake backends. See `ARCHITECTURE.md` for modules, ownership, threading and error mapping.
//!
//! | module | owner | what |
//! |---|---|---|
//! | [`ctx`], [`types`], [`events`], [`clients`], [`launcher`], [`runs`], [`config`], [`util`], [`testing`] | architect | shared context, types, bus, connections, runtime launch, safe mode |
//! | [`supervisor`] | M1 | plugin lifecycle, sandboxes, §5.2 protocol driver, surfaces, modals |
//! | [`broker`] | M2 | broker dispatcher and core methods, host dialogs, media, `net.fetch` |
//! | [`steam`] | M3 | `steam.*` methods, launch options, game files, shim link (CDP), L3 |
//! | [`api`], [`consent`], [`registry`] | M4 | HTTP/WebSocket API, consent, install/update/store |
//! | [`hardware`] | M5 | §11 knobs, leases, rules, `system.*` methods, looks |

#![deny(unsafe_code)]
#![warn(missing_docs)]

pub mod api;
pub mod broker;
pub mod clients;
pub mod config;
pub mod consent;
pub mod ctx;
pub mod events;
pub mod hardware;
pub mod launcher;
pub mod registry;
pub mod runs;
pub mod steam;
pub mod supervisor;
pub mod testing;
pub mod types;
pub mod util;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

pub use config::HostConfig;
pub use ctx::{HostCtx, ShutdownReason};

/// Start/stop hooks every service implements (a supertrait of each module trait). `start` runs
/// once after all services are wired, so a service may call others from it; `shutdown` runs
/// once, in reverse start order.
#[async_trait]
pub trait Component: Send + Sync {
    /// Start background work. An error aborts [`Host::start`] (fail closed).
    async fn start(&self) -> Result<(), StartError> {
        Ok(())
    }

    /// Stop background work and release what the component holds.
    async fn shutdown(&self) {}
}

/// The service table: one implementation of each module trait, shared through
/// [`HostCtx::svc`]. Modules call each other only through these traits.
#[derive(Clone)]
pub struct Services {
    /// M4: installed plugins, grants, plugin contexts.
    pub registry: Arc<dyn registry::Registry>,
    /// M1: sandboxes and surfaces.
    pub supervisor: Arc<dyn supervisor::Supervisor>,
    /// M2: the broker.
    pub broker: Arc<dyn broker::Broker>,
    /// M2: host-drawn dialogs.
    pub dialogs: Arc<dyn broker::Dialogs>,
    /// M2: re-encoded plugin images.
    pub media: Arc<dyn broker::Media>,
    /// M3: Steam and the shim.
    pub steam: Arc<dyn steam::SteamService>,
    /// M5: hardware.
    pub hardware: Arc<dyn hardware::Hardware>,
    /// M4: the API server.
    pub api: Arc<dyn api::ApiServer>,
}

/// The components in start order: registry (installed set, revocations), hardware (backends;
/// safe mode releases leases), steam (Steam root, shim), broker, supervisor (background
/// plugins), api (sockets last, so READY means every service is up). Dialogs and media are
/// part of the broker component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Registry,
    Hardware,
    Steam,
    Broker,
    Supervisor,
    Api,
}

const START_ORDER: [Part; 6] = [Part::Registry, Part::Hardware, Part::Steam, Part::Broker, Part::Supervisor, Part::Api];

impl Part {
    fn name(self) -> &'static str {
        match self {
            Part::Registry => "registry",
            Part::Hardware => "hardware",
            Part::Steam => "steam",
            Part::Broker => "broker",
            Part::Supervisor => "supervisor",
            Part::Api => "api",
        }
    }
}

impl Services {
    async fn start_part(&self, p: Part) -> Result<(), StartError> {
        match p {
            Part::Registry => self.registry.start().await,
            Part::Hardware => self.hardware.start().await,
            Part::Steam => self.steam.start().await,
            Part::Broker => self.broker.start().await,
            Part::Supervisor => self.supervisor.start().await,
            Part::Api => self.api.start().await,
        }
    }

    async fn shutdown_part(&self, p: Part) {
        match p {
            Part::Registry => self.registry.shutdown().await,
            Part::Hardware => self.hardware.shutdown().await,
            Part::Steam => self.steam.shutdown().await,
            Part::Broker => self.broker.shutdown().await,
            Part::Supervisor => self.supervisor.shutdown().await,
            Part::Api => self.api.shutdown().await,
        }
    }
}

/// Why the host could not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// hostd must not run as root (§1 "No root").
    #[error("refusing to run as root (uid 0): Bathysphere runs as the logged-in user")]
    Root,
    /// Paths could not be resolved.
    #[error("{0}")]
    Paths(#[from] bathys_proto::paths::PathsError),
    /// A directory or state file could not be prepared.
    #[error("cannot prepare {what}: {source}")]
    Io {
        /// What.
        what: &'static str,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// A component failed to start.
    #[error("{component} failed to start: {message}")]
    Component {
        /// Which.
        component: &'static str,
        /// Why.
        message: String,
    },
}

/// The host.
pub struct Host;

impl Host {
    /// Start a host: refuse root, record the run and decide safe mode (§4), open the context,
    /// build and wire the services, start them in order. On error, the components already
    /// started are shut down again and the error is returned.
    pub async fn start(config: HostConfig) -> Result<HostHandle, StartError> {
        if config.uid == 0 && !config.allow_root {
            return Err(StartError::Root);
        }
        let paths = config.paths.clone();
        util::fs::ensure_private_dir(&paths.state_dir, config.uid)
            .map_err(|source| StartError::Io { what: "the state directory", source })?;
        let started_ms = config.clock.now_ms();
        let safe_mode = runs::record_start(&paths.runs_file(), &paths.safe_mode_file(), config.safe, started_ms)
            .map_err(|source| StartError::Io { what: "runs.json", source })?;
        if let Some(r) = safe_mode.reason {
            tracing::warn!(reason = r.describe(), "starting in safe mode");
        }
        let ctx = HostCtx::open(ctx::CtxOptions {
            paths: paths.clone(),
            uid: config.uid,
            clock: config.clock.clone(),
            safe_mode,
            gamescope_env_file: config.gamescope_env_file.clone(),
        })
        .map_err(|source| StartError::Io { what: "the data, state, cache and run directories", source })?;

        let services = Services::build(&ctx, config);
        ctx.set_services(services.clone());

        let mut started = Vec::new();
        for part in START_ORDER {
            if let Err(e) = services.start_part(part).await {
                tracing::error!(component = part.name(), error = %e, "start failed; shutting down");
                ctx.request_shutdown(ShutdownReason::Fatal(e.to_string()));
                for p in started.iter().rev() {
                    services.shutdown_part(*p).await;
                }
                return Err(match e {
                    StartError::Component { .. } => e,
                    other => StartError::Component { component: part.name(), message: other.to_string() },
                });
            }
            tracing::debug!(component = part.name(), "started");
            started.push(part);
        }
        let watcher = tokio::spawn(watch_gamescope_env(ctx.clone()));
        Ok(HostHandle { ctx, services, started, started_ms, watcher })
    }
}

impl Services {
    /// Build every module from `config` (what [`Host::start`] does before wiring them into
    /// `ctx`). Unit tests build a table, replace the services they fake, and wire it with
    /// [`HostCtx::set_services`] (see [`testing`]).
    pub fn build(ctx: &HostCtx, config: HostConfig) -> Services {
        let registry = registry::build(ctx, config.registry);
        let supervisor = supervisor::build(ctx, config.supervisor);
        let broker::BrokerParts { broker, dialogs, media } = broker::build(ctx, config.broker);
        let steam = steam::build(ctx, config.steam);
        let hardware = hardware::build(ctx, config.hardware);
        let api = api::build(ctx, config.api);
        Services { registry, supervisor, broker, dialogs, media, steam, hardware, api }
    }
}

/// §2: hostd re-reads `%t/gamescope-environment` whenever it changes (it appears at Game Mode
/// start and CachyOS deletes it at Game Mode stop). Polled every 2 s (one small read).
async fn watch_gamescope_env(ctx: HostCtx) {
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if ctx.reload_gamescope_env() {
                    tracing::info!("gamescope environment changed");
                }
            }
            _ = ctx.shutdown_requested() => return,
        }
    }
}

/// A running host.
pub struct HostHandle {
    ctx: HostCtx,
    services: Services,
    started: Vec<Part>,
    started_ms: u64,
    watcher: tokio::task::JoinHandle<()>,
}

impl HostHandle {
    /// The context (tests reach services and state through it).
    pub fn ctx(&self) -> &HostCtx {
        &self.ctx
    }

    /// The service table.
    pub fn services(&self) -> &Services {
        &self.services
    }

    /// The unix socket path (`hostd.sock`).
    pub fn socket_path(&self) -> std::path::PathBuf {
        self.ctx.paths().socket_path()
    }

    /// Resolves once something requested shutdown (a signal handler, `safemode.set`, a fatal
    /// error in a component).
    pub async fn wait(&self) -> ShutdownReason {
        self.ctx.shutdown_requested().await
    }

    /// Stop every component in reverse start order, then record a clean exit in `runs.json`
    /// unless the reason is fatal. Returns the reason.
    pub async fn shutdown(self) -> ShutdownReason {
        self.ctx.request_shutdown(ShutdownReason::Requested);
        let reason = self.ctx.shutdown_reason().unwrap_or(ShutdownReason::Requested);
        for p in self.started.iter().rev() {
            tracing::debug!(component = p.name(), "stopping");
            self.services.shutdown_part(*p).await;
        }
        self.watcher.abort();
        if !matches!(reason, ShutdownReason::Fatal(_)) {
            if let Err(e) = runs::record_clean_exit(&self.ctx.paths().runs_file(), self.started_ms, self.ctx.now_ms()) {
                tracing::error!(error = %e, "could not record a clean exit in runs.json");
            }
        }
        reason
    }
}
