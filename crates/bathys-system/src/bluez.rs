// SPDX-License-Identifier: GPL-2.0-or-later
//! Bluetooth through BlueZ (SPEC §5.3 `system.bluetooth.*`, §11.2): the paired devices, the adapter's power, and
//! connecting or disconnecting a paired device. BlueZ (`org.bluez`, system bus) lets the session's user do all three;
//! hostd never pairs, scans, trusts, blocks, removes or renames anything.
//!
//! The adapter is the one that holds a paired device (a dock or a dongle can own `hci0` while the user's devices
//! are on `hci1`), else the lowest path. A device's battery is BlueZ's `Battery1`, else the kernel power supply whose
//! name holds the device's address (a DualSense is `ps-controller-battery-<address>`, other HID devices
//! `hid-<address>-battery`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bathys_proto::rpc::broker::{is_bluetooth_address, BluetoothDevice, BluetoothState};
use zbus::zvariant::{OwnedValue, Value};
use zbus::Connection;

use crate::error::{Error, Result};

/// BlueZ's bus name (system bus).
pub const BUS_NAME: &str = "org.bluez";
/// The adapter interface.
pub const ADAPTER: &str = "org.bluez.Adapter1";
/// The device interface.
pub const DEVICE: &str = "org.bluez.Device1";
/// The battery interface.
pub const BATTERY: &str = "org.bluez.Battery1";
/// The longest a connect or disconnect may take (BlueZ pages a device for up to about 20 s).
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// The longest BlueZ may take to list its objects.
const LIST_TIMEOUT: Duration = Duration::from_secs(5);

/// Bluetooth for `system.bluetooth.*`.
#[async_trait]
pub trait BluetoothControl: Send + Sync {
    /// The adapter and the paired devices (`available: false` without BlueZ or an adapter).
    async fn state(&self) -> Result<BluetoothState>;
    /// Turn the adapter on or off.
    async fn set_powered(&self, on: bool) -> Result<()>;
    /// Connect or disconnect the paired device at `address` (`AA:BB:CC:DD:EE:FF`, either case).
    async fn set_connected(&self, address: &str, connected: bool) -> Result<()>;
}

type Props = std::collections::HashMap<String, OwnedValue>;

fn prop<T: TryFrom<OwnedValue>>(props: &Props, key: &str) -> Option<T> {
    props
        .get(key)
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| T::try_from(v).ok())
}

/// One object of BlueZ's tree: its path and the properties of the interfaces it has.
struct Object {
    path: String,
    adapter: Option<Props>,
    device: Option<Props>,
    battery: Option<Props>,
}

/// The adapter path, its properties, and the paired devices (path, device and battery properties).
struct Tree {
    adapter: Option<(String, Props)>,
    paired: Vec<Object>,
}

impl Tree {
    fn of(objects: Vec<Object>) -> Tree {
        let (mut adapters, mut paired) = (Vec::new(), Vec::new());
        for o in objects {
            if let Some(a) = o.adapter {
                adapters.push((o.path, a));
            } else if o
                .device
                .as_ref()
                .is_some_and(|d| prop::<bool>(d, "Paired") == Some(true))
            {
                paired.push(o);
            }
        }
        adapters.sort_by(|a, b| a.0.cmp(&b.0));
        paired.sort_by(|a, b| a.path.cmp(&b.path));
        let holder = paired.iter().find_map(|d| {
            adapters
                .iter()
                .position(|(p, _)| d.path.starts_with(&format!("{p}/")))
        });
        let adapter = match holder {
            Some(i) => Some(adapters.swap_remove(i)),
            None => adapters.into_iter().next(),
        };
        Tree { adapter, paired }
    }

    fn device(&self, address: &str) -> Result<&Object> {
        self.paired
            .iter()
            .find(|o| {
                o.device
                    .as_ref()
                    .and_then(|d| prop::<String>(d, "Address"))
                    .is_some_and(|a| a.eq_ignore_ascii_case(address))
            })
            .ok_or_else(|| Error::invalid(format!("{address} is not a paired device")))
    }

    fn state(&self, fs_root: &Path) -> BluetoothState {
        let Some((_, adapter)) = &self.adapter else {
            return BluetoothState::default();
        };
        let devices = self
            .paired
            .iter()
            .filter_map(|o| {
                let d = o.device.as_ref()?;
                let address = prop::<String>(d, "Address")?.to_ascii_uppercase();
                if !is_bluetooth_address(&address) {
                    return None;
                }
                let battery = o
                    .battery
                    .as_ref()
                    .and_then(|b| prop::<u8>(b, "Percentage"))
                    .or_else(|| kernel_battery(fs_root, &address));
                Some(BluetoothDevice {
                    name: prop::<String>(d, "Alias")
                        .or_else(|| prop(d, "Name"))
                        .unwrap_or_else(|| address.clone()),
                    icon: prop(d, "Icon").unwrap_or_default(),
                    connected: prop(d, "Connected").unwrap_or(false),
                    battery: battery.filter(|b| *b <= 100),
                    address,
                })
            })
            .collect();
        BluetoothState {
            available: true,
            powered: prop(adapter, "Powered").unwrap_or(false),
            devices,
        }
    }
}

/// The battery percent of the kernel power supply whose name holds `address`.
fn kernel_battery(fs_root: &Path, address: &str) -> Option<u8> {
    let dir = fs_root.join("sys/class/power_supply");
    let needle = address.to_ascii_lowercase();
    std::fs::read_dir(&dir).ok()?.flatten().find_map(|e| {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if !name.contains(&needle) {
            return None;
        }
        std::fs::read_to_string(e.path().join("capacity"))
            .ok()?
            .trim()
            .parse()
            .ok()
    })
}

/// The BlueZ client.
#[derive(Clone)]
pub struct Bluez {
    conn: Connection,
    fs_root: PathBuf,
}

impl std::fmt::Debug for Bluez {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bluez").finish_non_exhaustive()
    }
}

impl Bluez {
    /// A client on the system bus `conn`; kernel batteries are read under `fs_root` (`/` on a device).
    pub fn with_connection(conn: Connection, fs_root: impl Into<PathBuf>) -> Bluez {
        Bluez {
            conn,
            fs_root: fs_root.into(),
        }
    }

    /// BlueZ's tree, or `None` when BlueZ does not run.
    async fn tree(&self) -> Result<Option<Tree>> {
        let om = zbus::fdo::ObjectManagerProxy::builder(&self.conn)
            .destination(BUS_NAME)?
            .path("/")?
            .build()
            .await?;
        let listed = tokio::time::timeout(LIST_TIMEOUT, om.get_managed_objects()).await;
        let objects = match listed
            .map_err(|_| Error::Timeout("BlueZ did not list its devices within 5 s".into()))?
        {
            Ok(o) => o,
            Err(e) => {
                let e = map_error(e.into());
                return if e.is_unsupported() { Ok(None) } else { Err(e) };
            }
        };
        let objects = objects
            .into_iter()
            .map(|(path, mut ifaces)| {
                let mut take = |i: &str| {
                    ifaces
                        .iter()
                        .find(|(n, _)| n.as_str() == i)
                        .map(|(n, _)| n.clone())
                        .and_then(|n| ifaces.remove(&n))
                };
                Object {
                    path: path.to_string(),
                    adapter: take(ADAPTER),
                    device: take(DEVICE),
                    battery: take(BATTERY),
                }
            })
            .collect();
        Ok(Some(Tree::of(objects)))
    }

    async fn call(
        &self,
        path: &str,
        interface: &str,
        member: &str,
        body: &(impl serde::Serialize + zbus::zvariant::DynamicType + Sync),
    ) -> Result<()> {
        let call = self
            .conn
            .call_method(Some(BUS_NAME), path, Some(interface), member, body);
        match tokio::time::timeout(CALL_TIMEOUT, call).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(e)) => Err(map_error(e)),
            Err(_) => Err(Error::Timeout(format!(
                "BlueZ did not answer {member} within 30 s"
            ))),
        }
    }
}

/// BlueZ's errors: `org.bluez.Error.NotReady` (the adapter is off), `InProgress` and the rest are `EBUSY` with
/// BlueZ's message; a refusal by BlueZ's policy is `ENOTSUP` (not available to hostd).
fn map_error(e: zbus::Error) -> Error {
    if let zbus::Error::MethodError(name, msg, _) = &e {
        let msg = msg.clone().unwrap_or_default();
        match name.as_str() {
            "org.bluez.Error.NotReady" => return Error::busy("Bluetooth is off"),
            n if n.starts_with("org.bluez.Error.") => {
                let what = n.trim_start_matches("org.bluez.Error.");
                return Error::busy(if msg.is_empty() {
                    what.to_string()
                } else {
                    format!("{what}: {msg}")
                });
            }
            _ => {}
        }
    }
    match Error::from(e) {
        Error::PermissionDenied(m) => {
            Error::NotAuthorized(format!("BlueZ did not authorize hostd: {m}"))
        }
        other => other,
    }
}

#[async_trait]
impl BluetoothControl for Bluez {
    async fn state(&self) -> Result<BluetoothState> {
        let (Some(tree), root) = (self.tree().await?, self.fs_root.clone()) else {
            return Ok(BluetoothState::default());
        };
        // Kernel batteries are files: read them off the async runtime.
        tokio::task::spawn_blocking(move || tree.state(&root))
            .await
            .map_err(|e| Error::DBus(e.to_string()))
    }

    async fn set_powered(&self, on: bool) -> Result<()> {
        let tree = self
            .tree()
            .await?
            .ok_or_else(|| Error::unsupported("BlueZ is not running"))?;
        let (path, _) = tree
            .adapter
            .ok_or_else(|| Error::unsupported("no Bluetooth adapter"))?;
        self.call(
            &path,
            "org.freedesktop.DBus.Properties",
            "Set",
            &(ADAPTER, "Powered", Value::from(on)),
        )
        .await
    }

    async fn set_connected(&self, address: &str, connected: bool) -> Result<()> {
        let tree = self
            .tree()
            .await?
            .ok_or_else(|| Error::unsupported("BlueZ is not running"))?;
        let o = tree.device(address)?;
        let is = o
            .device
            .as_ref()
            .and_then(|d| prop::<bool>(d, "Connected"))
            .unwrap_or(false);
        if is == connected {
            return Ok(());
        }
        self.call(
            &o.path,
            DEVICE,
            if connected { "Connect" } else { "Disconnect" },
            &(),
        )
        .await
    }
}

/// No system bus: no Bluetooth.
#[derive(Debug, Clone, Copy, Default)]
pub struct AbsentBluetooth;

#[async_trait]
impl BluetoothControl for AbsentBluetooth {
    async fn state(&self) -> Result<BluetoothState> {
        Ok(BluetoothState::default())
    }

    async fn set_powered(&self, _: bool) -> Result<()> {
        Err(Error::unsupported("no system bus"))
    }

    async fn set_connected(&self, _: &str, _: bool) -> Result<()> {
        Err(Error::unsupported("no system bus"))
    }
}

/// An in-memory adapter for tests and developer machines.
#[derive(Debug, Clone, Default)]
pub struct FakeBluetooth {
    state: Arc<Mutex<BluetoothState>>,
}

impl FakeBluetooth {
    /// An adapter that is on, with one paired controller and one paired headset.
    pub fn new() -> FakeBluetooth {
        let dev = |address: &str, name: &str, icon: &str, battery| BluetoothDevice {
            address: address.into(),
            name: name.into(),
            icon: icon.into(),
            connected: false,
            battery,
        };
        let state = BluetoothState {
            available: true,
            powered: true,
            devices: vec![
                dev(
                    "A0:AB:51:00:00:01",
                    "Wireless Controller",
                    "input-gaming",
                    Some(80),
                ),
                dev("10:94:97:00:00:02", "Headphones", "audio-headset", None),
            ],
        };
        FakeBluetooth {
            state: Arc::new(Mutex::new(state)),
        }
    }

    /// The state (tests change it).
    pub fn lock(&self) -> std::sync::MutexGuard<'_, BluetoothState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[async_trait]
impl BluetoothControl for FakeBluetooth {
    async fn state(&self) -> Result<BluetoothState> {
        Ok(self.lock().clone())
    }

    async fn set_powered(&self, on: bool) -> Result<()> {
        let mut s = self.lock();
        if !s.available {
            return Err(Error::unsupported("no Bluetooth adapter"));
        }
        s.powered = on;
        if !on {
            s.devices.iter_mut().for_each(|d| d.connected = false);
        }
        Ok(())
    }

    async fn set_connected(&self, address: &str, connected: bool) -> Result<()> {
        let mut s = self.lock();
        let powered = s.powered;
        let d = s
            .devices
            .iter_mut()
            .find(|d| d.address.eq_ignore_ascii_case(address))
            .ok_or_else(|| Error::invalid(format!("{address} is not a paired device")))?;
        if connected && !powered {
            return Err(Error::busy("Bluetooth is off"));
        }
        d.connected = connected;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(kv: &[(&str, Value<'_>)]) -> Props {
        kv.iter()
            .map(|(k, v)| {
                (
                    k.to_string(),
                    OwnedValue::try_from(v.try_clone().unwrap()).unwrap(),
                )
            })
            .collect()
    }

    fn device(path: &str, address: &str, paired: bool) -> Object {
        let d = props(&[
            ("Address", address.into()),
            ("Name", "Pad".into()),
            ("Paired", paired.into()),
        ]);
        Object {
            path: path.into(),
            adapter: None,
            device: Some(d),
            battery: None,
        }
    }

    fn adapter(path: &str, powered: bool) -> Object {
        Object {
            path: path.into(),
            adapter: Some(props(&[("Powered", powered.into())])),
            device: None,
            battery: None,
        }
    }

    #[test]
    fn the_adapter_holding_a_paired_device_wins_and_only_paired_devices_count() {
        let t = Tree::of(vec![
            adapter("/org/bluez/hci0", false),
            adapter("/org/bluez/hci1", true),
            device("/org/bluez/hci0/dev_X", "00:00:00:00:00:09", false),
            device("/org/bluez/hci1/dev_A", "aa:bb:cc:dd:ee:ff", true),
            device("/org/bluez/hci1/dev_B", "", true),
        ]);
        assert_eq!(t.adapter.as_ref().unwrap().0, "/org/bluez/hci1");
        let root = tempfile::tempdir().unwrap();
        let s = t.state(root.path());
        assert!(s.available && s.powered);
        assert_eq!(s.devices.len(), 1);
        assert_eq!(s.devices[0].address, "AA:BB:CC:DD:EE:FF");
        assert!(t.device("AA:BB:CC:DD:EE:FF").is_ok());
        assert_eq!(
            t.device("00:00:00:00:00:09").err().unwrap().code(),
            "EINVAL",
            "not paired"
        );
        // No paired device: the lowest adapter.
        assert_eq!(
            Tree::of(vec![
                adapter("/org/bluez/hci1", true),
                adapter("/org/bluez/hci0", true)
            ])
            .adapter
            .unwrap()
            .0,
            "/org/bluez/hci0"
        );
        assert!(!Tree::of(vec![]).state(root.path()).available);
    }

    #[test]
    fn a_device_without_battery1_reads_the_kernel_power_supply_named_for_it() {
        let root = tempfile::tempdir().unwrap();
        let ps = root
            .path()
            .join("sys/class/power_supply/ps-controller-battery-aa:bb:cc:dd:ee:ff");
        std::fs::create_dir_all(&ps).unwrap();
        std::fs::write(ps.join("capacity"), "65\n").unwrap();
        let t = Tree::of(vec![
            adapter("/org/bluez/hci0", true),
            device("/org/bluez/hci0/dev_A", "AA:BB:CC:DD:EE:FF", true),
        ]);
        assert_eq!(t.state(root.path()).devices[0].battery, Some(65));
    }
}
