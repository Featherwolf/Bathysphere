// SPDX-License-Identifier: GPL-2.0-or-later
//! A fake BlueZ: `org.freedesktop.DBus.ObjectManager` at `/`, adapter `hci0` with a settable `Powered`, and
//! devices with BlueZ's `Device1` properties and `Connect`/`Disconnect` (`org.bluez.Error.NotReady` while the
//! adapter is off), one with `Battery1`.

// zbus generates undocumented items for the (private) interface structs.
#![allow(missing_docs)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use zbus::Connection;

use crate::bluez::BUS_NAME;

/// BlueZ's errors the fake raises.
#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
pub enum BluezError {
    #[zbus(error)]
    ZBus(zbus::Error),
    NotReady(String),
}

/// The fake's state.
#[derive(Debug, Default)]
pub struct BluezState {
    /// The adapter is on.
    pub powered: bool,
    /// Connected devices by address.
    pub connected: BTreeMap<String, bool>,
}

/// The running fake.
#[derive(Debug, Clone)]
pub struct FakeBluez(Arc<Mutex<BluezState>>);

impl FakeBluez {
    /// The state.
    pub fn lock(&self) -> MutexGuard<'_, BluezState> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

struct Adapter(FakeBluez);

#[zbus::interface(name = "org.bluez.Adapter1")]
impl Adapter {
    #[zbus(property)]
    fn powered(&self) -> bool {
        self.0.lock().powered
    }

    #[zbus(property)]
    fn set_powered(&mut self, on: bool) {
        let mut s = self.0.lock();
        s.powered = on;
        if !on {
            s.connected.values_mut().for_each(|c| *c = false);
        }
    }
}

struct Device {
    st: FakeBluez,
    address: String,
    name: String,
    icon: String,
    paired: bool,
}

#[zbus::interface(name = "org.bluez.Device1")]
impl Device {
    #[zbus(property)]
    fn address(&self) -> String {
        self.address.clone()
    }

    #[zbus(property)]
    fn name(&self) -> String {
        self.name.clone()
    }

    #[zbus(property)]
    fn alias(&self) -> String {
        self.name.clone()
    }

    #[zbus(property)]
    fn icon(&self) -> String {
        self.icon.clone()
    }

    #[zbus(property)]
    fn paired(&self) -> bool {
        self.paired
    }

    #[zbus(property)]
    fn connected(&self) -> bool {
        self.st
            .lock()
            .connected
            .get(&self.address)
            .copied()
            .unwrap_or(false)
    }

    fn connect(&self) -> Result<(), BluezError> {
        let mut s = self.st.lock();
        if !s.powered {
            return Err(BluezError::NotReady("Resource Not Ready".into()));
        }
        s.connected.insert(self.address.clone(), true);
        Ok(())
    }

    fn disconnect(&self) {
        self.st.lock().connected.insert(self.address.clone(), false);
    }
}

struct Battery(u8);

#[zbus::interface(name = "org.bluez.Battery1")]
impl Battery {
    #[zbus(property)]
    fn percentage(&self) -> u8 {
        self.0
    }
}

/// Serve BlueZ on `conn`'s bus: `hci0` on, a paired controller (`A0:AB:51:00:00:01`, no `Battery1`), a paired
/// headset (`10:94:97:00:00:02`, `Battery1` 50 %) and an unpaired device (`00:11:22:33:44:55`).
pub async fn serve(conn: &Connection) -> zbus::Result<FakeBluez> {
    let st = FakeBluez(Arc::new(Mutex::new(BluezState {
        powered: true,
        ..Default::default()
    })));
    let srv = conn.object_server();
    srv.at("/", zbus::fdo::ObjectManager).await?;
    srv.at("/org/bluez/hci0", Adapter(st.clone())).await?;
    for (address, name, icon, paired) in [
        (
            "A0:AB:51:00:00:01",
            "Wireless Controller",
            "input-gaming",
            true,
        ),
        ("10:94:97:00:00:02", "Headphones", "audio-headset", true),
        ("00:11:22:33:44:55", "Speaker", "audio-card", false),
    ] {
        let path = format!("/org/bluez/hci0/dev_{}", address.replace(':', "_"));
        let d = Device {
            st: st.clone(),
            address: address.into(),
            name: name.into(),
            icon: icon.into(),
            paired,
        };
        srv.at(path.as_str(), d).await?;
        if address.starts_with("10:") {
            srv.at(path.as_str(), Battery(50)).await?;
        }
    }
    conn.request_name(BUS_NAME).await?;
    Ok(st)
}

struct Hung;

#[zbus::interface(name = "org.freedesktop.DBus.ObjectManager")]
impl Hung {
    async fn get_managed_objects(&self) -> zbus::fdo::ManagedObjects {
        std::future::pending().await
    }
}

/// Serve a BlueZ on `conn`'s bus that never answers `GetManagedObjects`.
pub async fn serve_hung(conn: &Connection) -> zbus::Result<()> {
    conn.object_server().at("/", Hung).await?;
    conn.request_name(BUS_NAME).await?;
    Ok(())
}
