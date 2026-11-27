// SPDX-License-Identifier: GPL-2.0-or-later
//! Connecting to gamescope's Wayland socket and probing its private globals.

use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::{Connection, Dispatch, QueueHandle};

use super::protocol::control::gamescope_control::{self, GamescopeControl};
use super::version::LAST_TESTED_CONTROL_VERSION;
use crate::error::{Error, Result};

/// Interface name of the action-binding manager global.
pub const ACTION_BINDING_MANAGER: &str = "gamescope_action_binding_manager";
/// Interface name of the control global.
pub const CONTROL: &str = "gamescope_control";
/// `gamescope_control.feature.look`.
pub const FEATURE_LOOK: u32 = 6;
/// Control version that added `set_look` / `unset_look`.
pub const CONTROL_SET_LOOK_SINCE: u32 = 5;

/// Default limit for one blocking Wayland exchange.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(3);

/// One `gamescope_control.feature_support` event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlFeature {
    /// `feature` enum value (`look` = 6, ...).
    pub feature: u32,
    /// Feature version.
    pub version: u32,
    /// Feature flags.
    pub flags: u32,
}

/// What gamescope's Wayland server offers us.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaylandProbe {
    /// Advertised version of `gamescope_action_binding_manager`, if present.
    pub action_binding: Option<u32>,
    /// Advertised version of `gamescope_control`, if present.
    pub control: Option<u32>,
    /// Features announced by `gamescope_control` on bind (the terminating `done` entry is dropped).
    pub control_features: Vec<ControlFeature>,
}

impl WaylandProbe {
    /// `gamescope_control.set_look` is usable: control ≥ v5 and the `look` feature announced.
    pub fn supports_control_looks(&self) -> bool {
        self.control.is_some_and(|v| v >= CONTROL_SET_LOOK_SINCE)
            && self
                .control_features
                .iter()
                .any(|f| f.feature == FEATURE_LOOK)
    }
}

/// Open the Unix socket; returns the stream for wayland-client and a clone used to
/// unblock it (shutdown) when an exchange times out.
pub(crate) fn open_socket(path: &Path) -> Result<(UnixStream, UnixStream)> {
    let stream = UnixStream::connect(path).map_err(|e| {
        Error::unsupported(format!(
            "cannot connect to gamescope at {}: {e}",
            path.display()
        ))
    })?;
    let guard = stream.try_clone()?;
    Ok((stream, guard))
}

pub(crate) fn connection(stream: UnixStream) -> Result<Connection> {
    Connection::from_socket(stream).map_err(|e| Error::Wayland(e.to_string()))
}

/// Run blocking Wayland work on tokio's blocking pool, bounded by `timeout`. On timeout the
/// socket is shut down so the blocked thread wakes up and ends.
pub(crate) async fn blocking<T: Send + 'static>(
    guard: UnixStream,
    timeout: Duration,
    what: &'static str,
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let task = tokio::task::spawn_blocking(f);
    match tokio::time::timeout(timeout, task).await {
        Ok(Ok(r)) => r,
        Ok(Err(join)) => Err(Error::Wayland(format!("{what}: {join}"))),
        Err(_) => {
            let _ = guard.shutdown(Shutdown::Both);
            Err(Error::Timeout(format!("gamescope Wayland: {what}")))
        }
    }
}

pub(crate) fn wayland_err(what: &str, e: impl std::fmt::Display) -> Error {
    Error::Wayland(format!("{what}: {e}"))
}

#[derive(Default)]
pub(crate) struct ControlState {
    pub(crate) features: Vec<ControlFeature>,
    pub(crate) done: bool,
}

impl Dispatch<WlRegistry, GlobalListContents> for ControlState {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<GamescopeControl, ()> for ControlState {
    fn event(
        state: &mut Self,
        _: &GamescopeControl,
        event: gamescope_control::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let gamescope_control::Event::FeatureSupport {
            feature,
            version,
            flags,
        } = event
        {
            if feature == 0 {
                state.done = true;
            } else {
                state.features.push(ControlFeature {
                    feature,
                    version,
                    flags,
                });
            }
        }
    }
}

/// A bound `gamescope_control`, with its feature list, for one blocking exchange.
pub(crate) struct ControlSession {
    pub(crate) conn: Connection,
    pub(crate) queue: wayland_client::EventQueue<ControlState>,
    pub(crate) state: ControlState,
    pub(crate) control: Option<GamescopeControl>,
    pub(crate) action_binding: Option<u32>,
    pub(crate) control_version: Option<u32>,
}

impl ControlSession {
    /// Blocking: registry round trip, bind control (v1..=7) if present, collect features.
    pub(crate) fn open(stream: UnixStream) -> Result<ControlSession> {
        let conn = connection(stream)?;
        let (globals, mut queue) =
            registry_queue_init::<ControlState>(&conn).map_err(|e| wayland_err("registry", e))?;
        let qh = queue.handle();
        let (action_binding, control_version) = globals.contents().with_list(|list| {
            let find = |name: &str| list.iter().find(|g| g.interface == name).map(|g| g.version);
            (find(ACTION_BINDING_MANAGER), find(CONTROL))
        });
        let mut state = ControlState::default();
        let control = match control_version {
            Some(_) => {
                let c: GamescopeControl = globals
                    .bind(&qh, 1..=LAST_TESTED_CONTROL_VERSION, ())
                    .map_err(|e| wayland_err("bind gamescope_control", e))?;
                queue
                    .roundtrip(&mut state)
                    .map_err(|e| wayland_err("roundtrip", e))?;
                Some(c)
            }
            None => None,
        };
        Ok(ControlSession {
            conn,
            queue,
            state,
            control,
            action_binding,
            control_version,
        })
    }

    pub(crate) fn probe(&self) -> WaylandProbe {
        WaylandProbe {
            action_binding: self.action_binding,
            control: self.control_version,
            control_features: self.state.features.clone(),
        }
    }

    pub(crate) fn roundtrip(&mut self) -> Result<()> {
        self.queue
            .roundtrip(&mut self.state)
            .map(|_| ())
            .map_err(|e| wayland_err("roundtrip", e))
    }
}

impl Drop for ControlSession {
    fn drop(&mut self) {
        if let Some(c) = self.control.take() {
            c.destroy();
            let _ = self.conn.flush();
        }
    }
}

/// List gamescope's private globals on `socket` and the features `gamescope_control`
/// announces. Takes one connection and two round trips; no state is changed.
pub async fn probe_wayland(socket: &Path, timeout: Duration) -> Result<WaylandProbe> {
    let (stream, guard) = open_socket(socket)?;
    blocking(guard, timeout, "probe", move || {
        Ok(ControlSession::open(stream)?.probe())
    })
    .await
}
