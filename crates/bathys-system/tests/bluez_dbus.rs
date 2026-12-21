// SPDX-License-Identifier: GPL-2.0-or-later
//! The BlueZ client against `bathys_system::bus_fakes::bluez` on a private `dbus-daemon`.

mod common;

use bathys_system::bluez::{BluetoothControl, Bluez};
use bathys_system::bus_fakes;
use common::PrivateBus;

#[tokio::test]
async fn paired_devices_power_and_connections() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let hostd = bus.connect().await;
    let root = tempfile::tempdir().unwrap();
    let client = Bluez::with_connection(hostd.clone(), root.path());
    // No BlueZ: unavailable, and nothing to change.
    assert!(!client.state().await.unwrap().available);
    assert_eq!(
        client.set_powered(true).await.unwrap_err().code(),
        "ENOTSUP"
    );

    let daemon = bus.connect().await;
    let bluez = bus_fakes::bluez::serve(&daemon).await.unwrap();
    let s = client.state().await.unwrap();
    assert!(s.available && s.powered);
    let seen: Vec<_> = s
        .devices
        .iter()
        .map(|d| {
            (
                d.address.as_str(),
                d.name.as_str(),
                d.icon.as_str(),
                d.battery,
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("10:94:97:00:00:02", "Headphones", "audio-headset", Some(50)),
            (
                "A0:AB:51:00:00:01",
                "Wireless Controller",
                "input-gaming",
                None
            ),
        ],
        "paired devices only, Battery1 read"
    );

    client
        .set_connected("a0:ab:51:00:00:01", true)
        .await
        .unwrap();
    assert_eq!(bluez.lock().connected.get("A0:AB:51:00:00:01"), Some(&true));
    assert!(client.state().await.unwrap().devices[1].connected);
    client
        .set_connected("A0:AB:51:00:00:01", true)
        .await
        .unwrap();
    assert_eq!(
        client
            .set_connected("00:11:22:33:44:55", true)
            .await
            .unwrap_err()
            .code(),
        "EINVAL",
        "not paired"
    );

    client.set_powered(false).await.unwrap();
    assert!(!bluez.lock().powered);
    assert!(!client.state().await.unwrap().powered);
    let e = client
        .set_connected("10:94:97:00:00:02", true)
        .await
        .unwrap_err();
    assert_eq!(
        (e.code(), e.to_string().contains("Bluetooth is off")),
        ("EBUSY", true)
    );
    client.set_powered(true).await.unwrap();
    client
        .set_connected("10:94:97:00:00:02", true)
        .await
        .unwrap();
    client
        .set_connected("10:94:97:00:00:02", false)
        .await
        .unwrap();
    assert_eq!(
        bluez.lock().connected.get("10:94:97:00:00:02"),
        Some(&false)
    );
}

#[tokio::test]
async fn a_bluez_that_never_lists_its_devices_times_out() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let daemon = bus.connect().await;
    bus_fakes::bluez::serve_hung(&daemon).await.unwrap();
    let client = Bluez::with_connection(bus.connect().await, "/nonexistent");
    let started = std::time::Instant::now();
    assert_eq!(client.state().await.unwrap_err().code(), "ETIMEDOUT");
    assert_eq!(
        client.set_powered(false).await.unwrap_err().code(),
        "ETIMEDOUT"
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(15));
}
