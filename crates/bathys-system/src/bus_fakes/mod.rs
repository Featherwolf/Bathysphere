// SPDX-License-Identifier: GPL-2.0-or-later
//! D-Bus fake services for tests and developer machines (SPEC §10 "fakes for
//! power-profiles-daemon, logind and the Hw1 provider on a private bus").
//!
//! Each `serve` function claims the real service's bus name on the given connection's bus
//! (normally a private `dbus-daemon`) and serves the same object paths, interfaces and
//! member types as the real daemon, so the real clients of this crate run against them
//! unchanged:
//!
//! | Module | Name | Backed by |
//! |---|---|---|
//! | [`hw1`] | `io.github.featherwolf.Bathysphere.Hw1` (+ the four remote names) | [`crate::hw1::FakeHw1`], callers = sender unique names |
//! | [`ppd`] | `org.freedesktop.UPower.PowerProfiles` | its own hold table (power-profiles-daemon's rules) |
//! | [`logind`] | `org.freedesktop.login1` | [`logind::LogindState`] |
//! | [`bluez`] | `org.bluez` | [`bluez::BluezState`] |
//!
//! None of them authorizes anything by uid; tests flip the fakes' switches instead.

pub mod bluez;
pub mod hw1;
pub mod logind;
pub mod ppd;

use futures_util::StreamExt;
use zbus::Connection;

/// Call `gone(name)` for every unique name that leaves the bus, until the connection closes.
pub(crate) fn on_name_lost(conn: &Connection, gone: impl Fn(String) + Send + 'static) {
    let conn = conn.clone();
    tokio::spawn(async move {
        let Ok(dbus) = zbus::fdo::DBusProxy::new(&conn).await else {
            return;
        };
        let Ok(mut changes) = dbus.receive_name_owner_changed().await else {
            return;
        };
        while let Some(sig) = changes.next().await {
            let Ok(args) = sig.args() else { continue };
            if args.name().starts_with(':') && args.new_owner().is_none() {
                gone(args.name().to_string());
            }
        }
    });
}
