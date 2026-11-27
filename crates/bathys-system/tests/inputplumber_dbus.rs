// SPDX-License-Identifier: GPL-2.0-or-later
//! The real InputPlumber client against a fake daemon on a private `dbus-daemon`, laid out
//! like InputPlumber `0f4b199`: composite device, D-Bus target with signals, manager.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bathys_system::inputplumber::{
    InputIntercept, InputPlumber, InterceptEvent, InterceptMode, BUS_NAME,
};
use common::PrivateBus;
use zbus::fdo;
use zbus::object_server::SignalEmitter;

type Log = Arc<Mutex<Vec<String>>>;

struct Composite {
    name: String,
    mode: u32,
    targets: Vec<String>,
    deny: bool,
    log: Log,
}

#[zbus::interface(name = "org.shadowblip.Input.CompositeDevice")]
impl Composite {
    #[zbus(property)]
    async fn name(&self) -> String {
        self.name.clone()
    }
    #[zbus(property)]
    async fn intercept_mode(&self) -> u32 {
        self.mode
    }
    #[zbus(property)]
    async fn set_intercept_mode(&mut self, mode: u32) -> fdo::Result<()> {
        if self.deny {
            return Err(fdo::Error::Failed(
                "Not authorized for org.shadowblip.Input.CompositeDevice.SetInterceptMode".into(),
            ));
        }
        self.log
            .lock()
            .unwrap()
            .push(format!("InterceptMode={mode}"));
        self.mode = mode;
        Ok(())
    }
    #[zbus(property)]
    async fn dbus_devices(&self) -> Vec<String> {
        self.targets.clone()
    }
    async fn set_intercept_activation(
        &self,
        activation_events: Vec<String>,
        target_event: String,
    ) -> fdo::Result<()> {
        self.log.lock().unwrap().push(format!(
            "SetInterceptActivation({}, {target_event})",
            activation_events.join("+")
        ));
        Ok(())
    }
}

struct Target;

#[zbus::interface(name = "org.shadowblip.Input.DBusDevice")]
impl Target {
    #[zbus(property)]
    async fn name(&self) -> String {
        "DBusDevice".into()
    }
    #[zbus(signal)]
    async fn input_event(
        emitter: &SignalEmitter<'_>,
        event: String,
        value: f64,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn touch_event(
        emitter: &SignalEmitter<'_>,
        event: String,
        index: u32,
        is_touching: bool,
        pressure: f64,
        x: f64,
        y: f64,
    ) -> zbus::Result<()>;
}

struct Manager;

#[zbus::interface(name = "org.shadowblip.InputManager")]
impl Manager {
    #[zbus(property)]
    async fn version(&self) -> String {
        "0.78.0".into()
    }
}

const DEV0: &str = "/org/shadowblip/InputPlumber/CompositeDevice0";
const DEV1: &str = "/org/shadowblip/InputPlumber/CompositeDevice1";
const T0: &str = "/org/shadowblip/InputPlumber/devices/target/dbus0";
const T1: &str = "/org/shadowblip/InputPlumber/devices/target/dbus1";

async fn daemon(bus: &PrivateBus, log: &Log, deny: bool) -> zbus::Connection {
    let comp = |n: &str, t: &str| Composite {
        name: n.into(),
        mode: 0,
        targets: vec![t.into()],
        deny,
        log: log.clone(),
    };
    zbus::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .name(BUS_NAME)
        .unwrap()
        // InputPlumber's main.rs serves an ObjectManager at its prefix.
        .serve_at("/org/shadowblip/InputPlumber", zbus::fdo::ObjectManager)
        .unwrap()
        .serve_at("/org/shadowblip/InputPlumber/Manager", Manager)
        .unwrap()
        // Out of numeric order on purpose: the client sorts by index.
        .serve_at(DEV1, comp("Legion Go Controller", T1))
        .unwrap()
        .serve_at(DEV0, comp("ROG Ally Controller", T0))
        .unwrap()
        .serve_at(T0, Target)
        .unwrap()
        .serve_at(T1, Target)
        .unwrap()
        .build()
        .await
        .unwrap()
}

#[tokio::test]
async fn probe_set_and_events() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let log: Log = Arc::default();
    let server = daemon(&bus, &log, false).await;
    let ip = InputPlumber::with_connection(bus.connect().await);

    let probe = ip.probe().await.unwrap();
    assert!(probe.present);
    assert_eq!(probe.version.as_deref(), Some("0.78.0"));
    let paths: Vec<_> = probe.devices.iter().map(|d| d.path.as_str()).collect();
    assert_eq!(paths, vec![DEV0, DEV1]);
    assert_eq!(probe.devices[0].name, "ROG Ally Controller");
    assert_eq!(probe.devices[0].dbus_devices, vec![T0.to_string()]);
    assert_eq!(probe.devices[0].intercept_mode, InterceptMode::None);

    let chord = vec![
        "Gamepad:Button:Guide".to_string(),
        "Gamepad:Button:East".to_string(),
    ];
    ip.set_intercept_activation(DEV0, &chord, "Gamepad:Button:QuickAccess2")
        .await
        .unwrap();
    ip.set_intercept_mode(DEV0, InterceptMode::Pass)
        .await
        .unwrap();
    assert_eq!(ip.intercept_mode(DEV0).await.unwrap(), InterceptMode::Pass);

    let mut events = ip.subscribe(DEV0).await.unwrap();
    let iface = server
        .object_server()
        .interface::<_, Target>(T0)
        .await
        .unwrap();
    Target::input_event(iface.signal_emitter(), "ui_accept".into(), 1.0)
        .await
        .unwrap();
    Target::touch_event(
        iface.signal_emitter(),
        "ui_touch".into(),
        0,
        true,
        1.0,
        0.25,
        0.75,
    )
    .await
    .unwrap();
    // A signal on the other device's target must not arrive here.
    let other = server
        .object_server()
        .interface::<_, Target>(T1)
        .await
        .unwrap();
    Target::input_event(other.signal_emitter(), "ui_back".into(), 1.0)
        .await
        .unwrap();

    let mut got = Vec::new();
    for _ in 0..2 {
        got.push(
            tokio::time::timeout(Duration::from_secs(5), events.recv())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    got.sort_by_key(|e| matches!(e, InterceptEvent::Touch { .. }));
    assert_eq!(
        got[0],
        InterceptEvent::Input {
            action: "ui_accept".into(),
            value: 1.0
        }
    );
    assert_eq!(
        got[1],
        InterceptEvent::Touch {
            action: "ui_touch".into(),
            index: 0,
            is_touching: true,
            pressure: 1.0,
            x: 0.25,
            y: 0.75
        }
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(300), events.recv())
            .await
            .is_err()
    );

    assert_eq!(
        ip.set_intercept_mode_all(InterceptMode::None)
            .await
            .unwrap(),
        vec![DEV0, DEV1]
    );
    assert_eq!(
        *log.lock().unwrap(),
        vec![
            "SetInterceptActivation(Gamepad:Button:Guide+Gamepad:Button:East, Gamepad:Button:QuickAccess2)",
            "InterceptMode=1",
            "InterceptMode=0",
            "InterceptMode=0",
        ]
    );

    // Invalid inputs never reach the daemon.
    assert_eq!(
        ip.set_intercept_mode(
            "/org/shadowblip/InputPlumber/Manager",
            InterceptMode::Always
        )
        .await
        .unwrap_err()
        .code(),
        "EINVAL"
    );
    assert_eq!(
        ip.set_intercept_activation(DEV0, &[], "Gamepad:Button:A")
            .await
            .unwrap_err()
            .code(),
        "EINVAL"
    );
    // A composite device that does not exist.
    assert_eq!(
        ip.intercept_mode("/org/shadowblip/InputPlumber/CompositeDevice7")
            .await
            .unwrap_err()
            .code(),
        "ENOTSUP"
    );
}

#[tokio::test]
async fn polkit_refusal_is_eperm() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let log: Log = Arc::default();
    let _server = daemon(&bus, &log, true).await;
    let ip = InputPlumber::with_connection(bus.connect().await);
    let err = ip
        .set_intercept_mode(DEV0, InterceptMode::Always)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "EPERM", "{err}");
    assert!(log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn absent_daemon() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let ip = InputPlumber::with_connection(bus.connect().await);
    let probe = ip.probe().await.unwrap();
    assert!(!probe.present);
    assert!(probe.devices.is_empty());
    assert_eq!(ip.devices().await.unwrap_err().code(), "ENOTSUP");
}

/// The event stream ends when InputPlumber removes the device (InterfacesRemoved from its
/// ObjectManager), and when the daemon leaves the bus (NameOwnerChanged).
#[tokio::test]
async fn event_stream_ends_with_the_device_or_the_daemon() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let log: Log = Arc::default();
    let server = daemon(&bus, &log, false).await;
    let ip = InputPlumber::with_connection(bus.connect().await);

    // Removing the other device does not end DEV0's stream.
    let mut ev0 = ip.subscribe(DEV0).await.unwrap();
    let mut ev1 = ip.subscribe(DEV1).await.unwrap();
    server
        .object_server()
        .remove::<Composite, _>(DEV1)
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), ev1.recv())
            .await
            .expect("DEV1 stream did not end after its removal"),
        None
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(300), ev0.recv())
            .await
            .is_err(),
        "DEV0 stream must stay open"
    );
    // Events still flow on DEV0.
    let t0 = server
        .object_server()
        .interface::<_, Target>(T0)
        .await
        .unwrap();
    Target::input_event(t0.signal_emitter(), "ui_accept".into(), 1.0)
        .await
        .unwrap();
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(5), ev0.recv())
            .await
            .unwrap(),
        Some(InterceptEvent::Input { .. })
    ));

    // The daemon exits: DEV0's stream ends too, although the client's connection stays up.
    drop(t0);
    drop(server);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), ev0.recv())
            .await
            .expect("stream did not end when the daemon left the bus"),
        None
    );
}
