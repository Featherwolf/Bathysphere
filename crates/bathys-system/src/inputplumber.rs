// SPDX-License-Identifier: GPL-2.0-or-later
//! InputPlumber intercept mode over D-Bus.
//!
//! On non-Valve handhelds where a root daemon owns the controller (Bazzite deck images,
//! ChimeraOS, SteamOS on ROG Ally/Legion Go), InputPlumber can stop forwarding gamepad
//! input to its virtual controller (and so to Steam and the game) and send it over D-Bus
//! instead. That is how an interactive overlay gets controller input without Steam
//! internals; OpenGamepadUI's overlay mode does exactly this.
//!
//! Interface, verified against InputPlumber `0f4b199` (GPL-3.0-or-later; we only speak its
//! D-Bus protocol, no code is copied):
//!
//! - Bus: **system** bus, name `org.shadowblip.InputPlumber`, `ObjectManager` at
//!   `/org/shadowblip/InputPlumber`.
//! - Composite devices at `/org/shadowblip/InputPlumber/CompositeDevice<N>`, interface
//!   `org.shadowblip.Input.CompositeDevice`:
//!   - property `InterceptMode` (u, rw): `0` None (everything to the virtual targets),
//!     `1` Pass (everything except the activation chord, which switches the device to
//!     Always), `2` Always (everything to D-Bus only), `3` GamepadOnly (gamepad events to
//!     D-Bus, keyboard/mouse still to targets). Unknown values are treated as None by the
//!     daemon.
//!   - method `SetInterceptActivation(as activation_events, s target_event)`: the chord
//!     (capability strings such as `Gamepad:Button:Guide`) that flips Pass → Always, and
//!     the event emitted on the D-Bus target when it does.
//!   - properties `Name` (s), `DbusDevices` (as): each composite device gets one D-Bus
//!     target (`/org/shadowblip/InputPlumber/devices/target/dbus<N>`).
//! - D-Bus targets implement `org.shadowblip.Input.DBusDevice` with signals
//!   `InputEvent(s event, d value)` and `TouchEvent(s event, u index, b is_touching,
//!   d pressure, d x, d y)`. Event names are InputPlumber actions (`ui_accept`, `ui_back`,
//!   `ui_up`, `ui_guide`, `ui_quick`, ...); buttons are `1.0`/`0.0`.
//! - Manager `org.shadowblip.InputManager` at `/org/shadowblip/InputPlumber/Manager`,
//!   property `Version` (s).
//!
//! Authorization: reading is allowed to anyone; `SetInterceptMode` and
//! `SetInterceptActivation` need polkit `auth_admin` unless the caller is in the
//! `inputplumber` or `wheel` group. Refusals come back as `Failed("Not authorized for ...")`
//! or `InteractiveAuthorizationRequired` and map to [`Error::PermissionDenied`] (`EPERM`).
//! The research notes are explicit that InputPlumber must not be enabled on a Steam Deck
//! (it would take the controller's hidraw away from Steam); this module never enables or
//! configures devices, it only toggles interception on devices InputPlumber already manages.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use zbus::names::BusName;
use zbus::proxy::CacheProperties;
use zbus::Connection;

use crate::dbus_util::child_nodes_from_introspection;
use crate::error::{Error, Result};

/// InputPlumber's bus name (system bus).
pub const BUS_NAME: &str = "org.shadowblip.InputPlumber";
/// Prefix of all InputPlumber object paths (also the ObjectManager path).
pub const BUS_PREFIX: &str = "/org/shadowblip/InputPlumber";
/// Path of the manager object.
pub const MANAGER_PATH: &str = "/org/shadowblip/InputPlumber/Manager";
/// Composite device interface.
pub const COMPOSITE_DEVICE_INTERFACE: &str = "org.shadowblip.Input.CompositeDevice";
/// D-Bus target device interface.
pub const DBUS_DEVICE_INTERFACE: &str = "org.shadowblip.Input.DBusDevice";

const COMPOSITE_PREFIX: &str = "CompositeDevice";

/// `InterceptMode` values of InputPlumber's `CompositeDevice`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[repr(u32)]
pub enum InterceptMode {
    /// Pass all input to the virtual target devices (normal operation).
    None = 0,
    /// Pass everything except the activation chord; the chord switches to [`InterceptMode::Always`].
    Pass = 1,
    /// Send all input to the D-Bus target only.
    Always = 2,
    /// Send gamepad input to the D-Bus target, keyboard and mouse to the targets.
    GamepadOnly = 3,
}

impl InterceptMode {
    /// Decode the wire value; unknown values are `None`, as InputPlumber itself treats them.
    pub fn from_u32(v: u32) -> InterceptMode {
        match v {
            1 => InterceptMode::Pass,
            2 => InterceptMode::Always,
            3 => InterceptMode::GamepadOnly,
            _ => InterceptMode::None,
        }
    }

    /// Wire value.
    pub fn as_u32(self) -> u32 {
        self as u32
    }
}

/// One InputPlumber composite device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompositeDevice {
    /// Object path, e.g. `/org/shadowblip/InputPlumber/CompositeDevice0`.
    pub path: String,
    /// Device name (`Name` property), empty if unreadable.
    pub name: String,
    /// Current intercept mode.
    pub intercept_mode: InterceptMode,
    /// D-Bus target devices that receive intercepted input.
    pub dbus_devices: Vec<String>,
}

/// Result of [`InputIntercept::probe`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputPlumberProbe {
    /// InputPlumber owns (or can be activated as) its bus name.
    pub present: bool,
    /// Manager `Version`, if readable.
    pub version: Option<String>,
    /// Managed composite devices.
    pub devices: Vec<CompositeDevice>,
}

/// An event delivered by a D-Bus target while input is intercepted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum InterceptEvent {
    /// `InputEvent(event, value)`: a button (1.0 pressed / 0.0 released) or an axis value.
    Input {
        /// InputPlumber action name, e.g. `ui_accept`.
        action: String,
        /// Value.
        value: f64,
    },
    /// `TouchEvent(...)`.
    Touch {
        /// Action name, e.g. `ui_touch`.
        action: String,
        /// Touch point index.
        index: u32,
        /// Finger down.
        is_touching: bool,
        /// Pressure 0..1.
        pressure: f64,
        /// X 0..1.
        x: f64,
        /// Y 0..1.
        y: f64,
    },
}

/// A stream of [`InterceptEvent`]s for one composite device. Ends (`None`) when the device
/// or its D-Bus target is removed (`ObjectManager.InterfacesRemoved` at
/// `/org/shadowblip/InputPlumber`), when InputPlumber's bus name changes owner (daemon exit
/// or restart: device paths are then reassigned, so subscribe again), or when the bus
/// connection closes. Dropping it unsubscribes.
pub struct InterceptEvents {
    rx: mpsc::UnboundedReceiver<InterceptEvent>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl std::fmt::Debug for InterceptEvents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InterceptEvents").finish_non_exhaustive()
    }
}

impl InterceptEvents {
    fn new(
        rx: mpsc::UnboundedReceiver<InterceptEvent>,
        tasks: Vec<tokio::task::JoinHandle<()>>,
    ) -> Self {
        InterceptEvents { rx, tasks }
    }

    /// Next event, `None` once the source is gone.
    pub async fn recv(&mut self) -> Option<InterceptEvent> {
        self.rx.recv().await
    }
}

impl futures_core::Stream for InterceptEvents {
    type Item = InterceptEvent;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<InterceptEvent>> {
        self.rx.poll_recv(cx)
    }
}

impl Drop for InterceptEvents {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

/// InputPlumber intercept control. Implemented by [`InputPlumber`] (real, system bus) and
/// [`FakeInputPlumber`].
#[async_trait]
pub trait InputIntercept: Send + Sync {
    /// Is InputPlumber there, which version, which devices.
    async fn probe(&self) -> Result<InputPlumberProbe>;
    /// Composite devices InputPlumber manages now.
    async fn devices(&self) -> Result<Vec<CompositeDevice>>;
    /// Current intercept mode of `device` (an object path from [`InputIntercept::devices`]).
    async fn intercept_mode(&self, device: &str) -> Result<InterceptMode>;
    /// Change the intercept mode of `device`.
    async fn set_intercept_mode(&self, device: &str, mode: InterceptMode) -> Result<()>;
    /// Set the chord that switches `device` from [`InterceptMode::Pass`] to
    /// [`InterceptMode::Always`], and the event then sent on the D-Bus target.
    /// Capability strings must contain `Button` or start with `Keyboard`
    /// (e.g. `Gamepad:Button:Guide`, `Gamepad:Button:East`).
    async fn set_intercept_activation(
        &self,
        device: &str,
        activation: &[String],
        target: &str,
    ) -> Result<()>;
    /// Subscribe to intercepted input of `device`.
    async fn subscribe(&self, device: &str) -> Result<InterceptEvents>;

    /// Set `mode` on every device; returns the devices changed.
    async fn set_intercept_mode_all(&self, mode: InterceptMode) -> Result<Vec<String>> {
        let mut changed = Vec::new();
        for d in self.devices().await? {
            self.set_intercept_mode(&d.path, mode).await?;
            changed.push(d.path);
        }
        Ok(changed)
    }
}

fn check_device_path(device: &str) -> Result<()> {
    let valid = device
        .strip_prefix(BUS_PREFIX)
        .and_then(|r| r.strip_prefix('/'))
        .and_then(|r| r.strip_prefix(COMPOSITE_PREFIX))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    if valid {
        Ok(())
    } else {
        Err(Error::invalid(format!(
            "not an InputPlumber composite device path: {device:?}"
        )))
    }
}

fn check_activation(activation: &[String], target: &str) -> Result<()> {
    if activation.is_empty() {
        return Err(Error::invalid("activation chord is empty"));
    }
    for ev in activation
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(target))
    {
        if !(ev.contains("Button") || ev.starts_with("Keyboard")) {
            return Err(Error::invalid(format!(
                "{ev:?} is not a button or keyboard capability"
            )));
        }
    }
    Ok(())
}

mod proxies {
    #[zbus::proxy(
        interface = "org.shadowblip.Input.CompositeDevice",
        default_service = "org.shadowblip.InputPlumber"
    )]
    pub(super) trait CompositeDevice {
        #[zbus(property)]
        fn name(&self) -> zbus::Result<String>;
        #[zbus(property)]
        fn intercept_mode(&self) -> zbus::Result<u32>;
        #[zbus(property)]
        fn set_intercept_mode(&self, value: u32) -> zbus::Result<()>;
        #[zbus(property)]
        fn dbus_devices(&self) -> zbus::Result<Vec<String>>;
        fn set_intercept_activation(
            &self,
            activation_events: &[String],
            target_event: &str,
        ) -> zbus::Result<()>;
    }

    #[zbus::proxy(
        interface = "org.shadowblip.Input.DBusDevice",
        default_service = "org.shadowblip.InputPlumber"
    )]
    pub(super) trait DBusDevice {
        #[zbus(signal)]
        fn input_event(&self, event: String, value: f64) -> zbus::Result<()>;
        #[zbus(signal)]
        fn touch_event(
            &self,
            event: String,
            index: u32,
            is_touching: bool,
            pressure: f64,
            x: f64,
            y: f64,
        ) -> zbus::Result<()>;
    }

    #[zbus::proxy(
        interface = "org.shadowblip.InputManager",
        default_service = "org.shadowblip.InputPlumber",
        default_path = "/org/shadowblip/InputPlumber/Manager"
    )]
    pub(super) trait InputManager {
        #[zbus(property)]
        fn version(&self) -> zbus::Result<String>;
    }
}

use proxies::{CompositeDeviceProxy, DBusDeviceProxy, InputManagerProxy};

/// The real InputPlumber client (system bus).
#[derive(Debug, Clone)]
pub struct InputPlumber {
    conn: Connection,
    timeout: Duration,
}

impl InputPlumber {
    /// Connect to the system bus.
    pub async fn connect() -> Result<Self> {
        Ok(Self::with_connection(Connection::system().await?))
    }

    /// Use an existing connection (tests use a private bus).
    pub fn with_connection(conn: Connection) -> Self {
        InputPlumber {
            conn,
            timeout: Duration::from_secs(5),
        }
    }

    /// Change the per-call timeout (default 5 s).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    async fn timed<T>(&self, what: &str, fut: impl Future<Output = zbus::Result<T>>) -> Result<T> {
        match tokio::time::timeout(self.timeout, fut).await {
            Ok(r) => r.map_err(Error::from),
            Err(_) => Err(Error::Timeout(format!("InputPlumber: {what}"))),
        }
    }

    async fn composite(&self, device: &str) -> Result<CompositeDeviceProxy<'static>> {
        check_device_path(device)?;
        let b = CompositeDeviceProxy::builder(&self.conn)
            .path(device.to_string())?
            .cache_properties(CacheProperties::No);
        self.timed("proxy", b.build()).await
    }

    async fn present(&self) -> Result<bool> {
        let dbus = self
            .timed("bus proxy", zbus::fdo::DBusProxy::new(&self.conn))
            .await?;
        let name = BusName::try_from(BUS_NAME).map_err(|e| Error::DBus(e.to_string()))?;
        if self
            .timed("NameHasOwner", async {
                dbus.name_has_owner(name).await.map_err(Into::into)
            })
            .await?
        {
            return Ok(true);
        }
        let names = self
            .timed("ListActivatableNames", async {
                dbus.list_activatable_names().await.map_err(Into::into)
            })
            .await?;
        Ok(names.iter().any(|n| n.as_str() == BUS_NAME))
    }

    async fn device_info(&self, path: &str) -> Result<CompositeDevice> {
        let p = self.composite(path).await?;
        let mode = self.timed("InterceptMode", p.intercept_mode()).await?;
        let name = self.timed("Name", p.name()).await.unwrap_or_default();
        let dbus_devices = self
            .timed("DbusDevices", p.dbus_devices())
            .await
            .unwrap_or_default();
        Ok(CompositeDevice {
            path: path.to_string(),
            name,
            intercept_mode: InterceptMode::from_u32(mode),
            dbus_devices,
        })
    }
}

#[async_trait]
impl InputIntercept for InputPlumber {
    async fn probe(&self) -> Result<InputPlumberProbe> {
        if !self.present().await? {
            return Ok(InputPlumberProbe::default());
        }
        let manager = InputManagerProxy::builder(&self.conn).cache_properties(CacheProperties::No);
        let version = match self.timed("proxy", manager.build()).await {
            Ok(m) => self.timed("Version", m.version()).await.ok(),
            Err(_) => None,
        };
        let devices = match self.devices().await {
            Ok(d) => d,
            // Activatable but failed to start (Bazzite masks the unit on Valve hardware).
            Err(Error::Unsupported(_)) => return Ok(InputPlumberProbe::default()),
            Err(e) => return Err(e),
        };
        Ok(InputPlumberProbe {
            present: true,
            version,
            devices,
        })
    }

    async fn devices(&self) -> Result<Vec<CompositeDevice>> {
        let intro = zbus::fdo::IntrospectableProxy::builder(&self.conn)
            .destination(BUS_NAME)?
            .path(BUS_PREFIX)?
            .cache_properties(CacheProperties::No);
        let intro = self.timed("proxy", intro.build()).await?;
        let xml = self
            .timed("Introspect", async {
                intro.introspect().await.map_err(Into::into)
            })
            .await?;
        let mut paths: Vec<(u64, String)> = child_nodes_from_introspection(&xml)
            .into_iter()
            .filter_map(|n| {
                let idx = n.strip_prefix(COMPOSITE_PREFIX)?.parse::<u64>().ok()?;
                Some((idx, format!("{BUS_PREFIX}/{n}")))
            })
            .collect();
        paths.sort();
        let mut out = Vec::with_capacity(paths.len());
        for (_, path) in paths {
            match self.device_info(&path).await {
                Ok(d) => out.push(d),
                // A device that vanished between introspection and the read is skipped.
                Err(Error::Unsupported(_)) => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    }

    async fn intercept_mode(&self, device: &str) -> Result<InterceptMode> {
        let p = self.composite(device).await?;
        Ok(InterceptMode::from_u32(
            self.timed("InterceptMode", p.intercept_mode()).await?,
        ))
    }

    async fn set_intercept_mode(&self, device: &str, mode: InterceptMode) -> Result<()> {
        let p = self.composite(device).await?;
        self.timed("set InterceptMode", p.set_intercept_mode(mode.as_u32()))
            .await
    }

    async fn set_intercept_activation(
        &self,
        device: &str,
        activation: &[String],
        target: &str,
    ) -> Result<()> {
        check_activation(activation, target)?;
        let p = self.composite(device).await?;
        self.timed(
            "SetInterceptActivation",
            p.set_intercept_activation(activation, target),
        )
        .await
    }

    async fn subscribe(&self, device: &str) -> Result<InterceptEvents> {
        let info = self.device_info(device).await?;
        if info.dbus_devices.is_empty() {
            return Err(Error::unsupported(format!("{device} has no D-Bus target")));
        }
        // Subscribe to the end conditions first, so a removal while the event streams are
        // being set up is not missed.
        let dbus = self
            .timed("bus proxy", zbus::fdo::DBusProxy::new(&self.conn))
            .await?;
        let mut owner_changes = self
            .timed(
                "subscribe NameOwnerChanged",
                dbus.receive_name_owner_changed_with_args(&[(0, BUS_NAME)]),
            )
            .await?;
        let om = zbus::fdo::ObjectManagerProxy::builder(&self.conn)
            .destination(BUS_NAME)?
            .path(BUS_PREFIX)?
            .cache_properties(CacheProperties::No);
        let om = self.timed("proxy", om.build()).await?;
        let mut removals = self
            .timed(
                "subscribe InterfacesRemoved",
                om.receive_interfaces_removed(),
            )
            .await?;

        let (tx, rx) = mpsc::unbounded_channel();
        let mut tasks = Vec::new();
        let targets = info.dbus_devices.clone();
        for target in info.dbus_devices {
            let b = DBusDeviceProxy::builder(&self.conn)
                .path(target.clone())?
                .cache_properties(CacheProperties::No);
            let proxy = self.timed("proxy", b.build()).await?;
            let mut inputs = self
                .timed("subscribe InputEvent", proxy.receive_input_event())
                .await?;
            let mut touches = self
                .timed("subscribe TouchEvent", proxy.receive_touch_event())
                .await?;
            let tx_in = tx.clone();
            tasks.push(tokio::spawn(async move {
                while let Some(sig) = inputs.next().await {
                    let Ok(a) = sig.args() else { continue };
                    let ev = InterceptEvent::Input {
                        action: a.event,
                        value: a.value,
                    };
                    if tx_in.send(ev).is_err() {
                        break;
                    }
                }
            }));
            let tx_touch = tx.clone();
            tasks.push(tokio::spawn(async move {
                while let Some(sig) = touches.next().await {
                    let Ok(a) = sig.args() else { continue };
                    let ev = InterceptEvent::Touch {
                        action: a.event,
                        index: a.index,
                        is_touching: a.is_touching,
                        pressure: a.pressure,
                        x: a.x,
                        y: a.y,
                    };
                    if tx_touch.send(ev).is_err() {
                        break;
                    }
                }
            }));
        }
        drop(tx);

        // End the stream (by stopping every forwarder, which drops the last senders) when
        // the device, one of its targets, or the daemon goes away.
        let forwarders: Vec<tokio::task::AbortHandle> =
            tasks.iter().map(|t| t.abort_handle()).collect();
        let device_path = device.to_string();
        tasks.push(tokio::spawn(async move {
            loop {
                tokio::select! {
                    sig = owner_changes.next() => {
                        // Any owner change of org.shadowblip.InputPlumber ends this
                        // subscription; a stream end means the connection closed.
                        let _ = sig;
                        break;
                    }
                    sig = removals.next() => {
                        let Some(sig) = sig else { break };
                        let Ok(a) = sig.args() else { continue };
                        let path = a.object_path().as_str();
                        let has = |iface: &str| a.interfaces().iter().any(|i| i.as_str() == iface);
                        if (path == device_path && has(COMPOSITE_DEVICE_INTERFACE))
                            || (targets.iter().any(|t| t == path) && has(DBUS_DEVICE_INTERFACE))
                        {
                            break;
                        }
                    }
                }
            }
            for f in forwarders {
                f.abort();
            }
        }));
        Ok(InterceptEvents::new(rx, tasks))
    }
}

// ---- fake ---------------------------------------------------------------------------

/// A call the fake accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakeInputCall {
    /// `InterceptMode` set.
    SetInterceptMode(String, InterceptMode),
    /// `SetInterceptActivation` called.
    SetInterceptActivation(String, Vec<String>, String),
}

#[derive(Debug, Default)]
struct FakeState {
    present: bool,
    devices: Vec<CompositeDevice>,
    calls: Vec<FakeInputCall>,
    subscribers: HashMap<String, Vec<mpsc::UnboundedSender<InterceptEvent>>>,
    deny_writes: bool,
}

/// In-memory [`InputIntercept`]. Clones share state.
#[derive(Debug, Clone, Default)]
pub struct FakeInputPlumber {
    state: Arc<Mutex<FakeState>>,
}

impl FakeInputPlumber {
    /// InputPlumber absent.
    pub fn absent() -> Self {
        Self::default()
    }

    /// InputPlumber present with `n` composite devices (`CompositeDevice0..n`), each with one
    /// D-Bus target, in [`InterceptMode::None`].
    pub fn with_devices(n: usize) -> Self {
        let f = Self::default();
        {
            let mut s = f.lock();
            s.present = true;
            s.devices = (0..n)
                .map(|i| CompositeDevice {
                    path: format!("{BUS_PREFIX}/{COMPOSITE_PREFIX}{i}"),
                    name: format!("Fake Gamepad {i}"),
                    intercept_mode: InterceptMode::None,
                    dbus_devices: vec![format!("{BUS_PREFIX}/devices/target/dbus{i}")],
                })
                .collect();
        }
        f
    }

    /// Refuse writes like polkit does for users outside the `inputplumber`/`wheel` groups.
    pub fn deny_writes(&self, deny: bool) {
        self.lock().deny_writes = deny;
    }

    /// Deliver `event` to subscribers of `device`.
    pub fn emit(&self, device: &str, event: InterceptEvent) {
        let mut s = self.lock();
        if let Some(subs) = s.subscribers.get_mut(device) {
            subs.retain(|tx| tx.send(event.clone()).is_ok());
        }
    }

    /// Remove `device` as InputPlumber does when the controller goes away: its
    /// subscriptions end.
    pub fn remove_device(&self, device: &str) {
        let mut s = self.lock();
        s.devices.retain(|d| d.path != device);
        s.subscribers.remove(device);
    }

    /// Accepted writes.
    pub fn calls(&self) -> Vec<FakeInputCall> {
        self.lock().calls.clone()
    }

    fn lock(&self) -> MutexGuard<'_, FakeState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn device_index(s: &FakeState, device: &str) -> Result<usize> {
        check_device_path(device)?;
        s.devices
            .iter()
            .position(|d| d.path == device)
            .ok_or_else(|| Error::unsupported(format!("{device} not present")))
    }

    fn check_present(s: &FakeState) -> Result<()> {
        if s.present {
            Ok(())
        } else {
            Err(Error::unsupported("InputPlumber not present"))
        }
    }

    fn check_write(s: &FakeState, action: &str) -> Result<()> {
        if s.deny_writes {
            Err(Error::PermissionDenied(format!(
                "Not authorized for org.shadowblip.Input.CompositeDevice.{action}"
            )))
        } else {
            Ok(())
        }
    }
}

#[async_trait]
impl InputIntercept for FakeInputPlumber {
    async fn probe(&self) -> Result<InputPlumberProbe> {
        let s = self.lock();
        if !s.present {
            return Ok(InputPlumberProbe::default());
        }
        Ok(InputPlumberProbe {
            present: true,
            version: Some("fake".into()),
            devices: s.devices.clone(),
        })
    }

    async fn devices(&self) -> Result<Vec<CompositeDevice>> {
        let s = self.lock();
        Self::check_present(&s)?;
        Ok(s.devices.clone())
    }

    async fn intercept_mode(&self, device: &str) -> Result<InterceptMode> {
        let s = self.lock();
        Self::check_present(&s)?;
        let i = Self::device_index(&s, device)?;
        Ok(s.devices[i].intercept_mode)
    }

    async fn set_intercept_mode(&self, device: &str, mode: InterceptMode) -> Result<()> {
        let mut s = self.lock();
        Self::check_present(&s)?;
        let i = Self::device_index(&s, device)?;
        Self::check_write(&s, "SetInterceptMode")?;
        s.devices[i].intercept_mode = mode;
        s.calls
            .push(FakeInputCall::SetInterceptMode(device.to_string(), mode));
        Ok(())
    }

    async fn set_intercept_activation(
        &self,
        device: &str,
        activation: &[String],
        target: &str,
    ) -> Result<()> {
        check_activation(activation, target)?;
        let mut s = self.lock();
        Self::check_present(&s)?;
        Self::device_index(&s, device)?;
        Self::check_write(&s, "SetInterceptActivation")?;
        s.calls.push(FakeInputCall::SetInterceptActivation(
            device.to_string(),
            activation.to_vec(),
            target.to_string(),
        ));
        Ok(())
    }

    async fn subscribe(&self, device: &str) -> Result<InterceptEvents> {
        let mut s = self.lock();
        Self::check_present(&s)?;
        Self::device_index(&s, device)?;
        let (tx, rx) = mpsc::unbounded_channel();
        s.subscribers
            .entry(device.to_string())
            .or_default()
            .push(tx);
        Ok(InterceptEvents::new(rx, Vec::new()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_encoding() {
        for m in [
            InterceptMode::None,
            InterceptMode::Pass,
            InterceptMode::Always,
            InterceptMode::GamepadOnly,
        ] {
            assert_eq!(InterceptMode::from_u32(m.as_u32()), m);
        }
        assert_eq!(InterceptMode::from_u32(99), InterceptMode::None);
        assert_eq!(InterceptMode::Always.as_u32(), 2);
    }

    #[test]
    fn path_and_chord_validation() {
        assert!(check_device_path("/org/shadowblip/InputPlumber/CompositeDevice0").is_ok());
        assert!(check_device_path("/org/shadowblip/InputPlumber/CompositeDevice12").is_ok());
        assert!(check_device_path("/org/shadowblip/InputPlumber/CompositeDevice").is_err());
        assert!(check_device_path("/org/shadowblip/InputPlumber/Manager").is_err());
        assert!(check_device_path("/com/steampowered/SteamOSManager1").is_err());
        let chord = vec![
            "Gamepad:Button:Guide".to_string(),
            "Gamepad:Button:East".to_string(),
        ];
        assert!(check_activation(&chord, "Gamepad:Button:QuickAccess2").is_ok());
        assert!(check_activation(&[], "Gamepad:Button:QuickAccess2").is_err());
        assert!(check_activation(&["Gamepad:Axis:LeftStick".into()], "Gamepad:Button:A").is_err());
    }

    #[tokio::test]
    async fn fake_roundtrip() {
        let ip = FakeInputPlumber::with_devices(2);
        let dev = "/org/shadowblip/InputPlumber/CompositeDevice1";
        let mut events = ip.subscribe(dev).await.unwrap();
        ip.set_intercept_mode(dev, InterceptMode::Always)
            .await
            .unwrap();
        assert_eq!(ip.intercept_mode(dev).await.unwrap(), InterceptMode::Always);
        ip.emit(
            dev,
            InterceptEvent::Input {
                action: "ui_accept".into(),
                value: 1.0,
            },
        );
        assert_eq!(
            events.recv().await,
            Some(InterceptEvent::Input {
                action: "ui_accept".into(),
                value: 1.0
            })
        );
        ip.deny_writes(true);
        assert_eq!(
            ip.set_intercept_mode(dev, InterceptMode::None)
                .await
                .unwrap_err()
                .code(),
            "EPERM"
        );
        ip.deny_writes(false);
        assert_eq!(
            ip.set_intercept_mode_all(InterceptMode::None)
                .await
                .unwrap()
                .len(),
            2
        );
        ip.remove_device(dev);
        assert_eq!(events.recv().await, None, "removal ends the stream");
        assert!(ip.intercept_mode(dev).await.unwrap_err().is_unsupported());
        assert!(FakeInputPlumber::absent()
            .devices()
            .await
            .unwrap_err()
            .is_unsupported());
        assert!(!FakeInputPlumber::absent().probe().await.unwrap().present);
    }
}
