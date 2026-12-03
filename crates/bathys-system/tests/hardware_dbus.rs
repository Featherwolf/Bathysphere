// SPDX-License-Identifier: GPL-2.0-or-later
//! Phase H clients against the D-Bus fakes of `bathys_system::bus_fakes` on a private
//! `dbus-daemon`: power-profiles-daemon holds, the logind reader, the Hw1 client (and the
//! fake's introspection against `schemas/hw1.xml`), and the hardware part of health.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bathys_system::bus_fakes;
use bathys_system::health::{hardware_health, HealthSources};
use bathys_system::hw1::{
    schema, BoostSet, CpuLimitsSet, FakeHw1, Hw1Client, Hw1Control, ProviderState, KNOBS,
};
use bathys_system::logind::{Logind, SleepEvent};
use bathys_system::power_profiles::{EnergyControl, EnergyDaemon, PowerProfiles};
use bathys_system::steamos_manager::{FakeHardware, HwInterface, TdpState};
use common::PrivateBus;
use futures_util::StreamExt;

async fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..100 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test]
async fn power_profiles_holds() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let daemon = bus.connect().await;
    let ppd = bus_fakes::ppd::serve(&daemon, "multiple").await.unwrap();
    let hostd = bus.connect().await;
    let client = PowerProfiles::with_connection(hostd.clone());

    let probe = client.probe().await.unwrap();
    assert!(probe.present);
    assert_eq!(probe.daemon, Some(EnergyDaemon::PowerProfilesDaemon));
    assert_eq!(probe.profiles, ["power-saver", "balanced", "performance"]);

    assert_eq!(
        client
            .set_energy("io.example.a", "turbo", "r")
            .await
            .unwrap_err()
            .code(),
        "EINVAL"
    );
    client
        .set_energy("io.example.a", "performance", "game")
        .await
        .unwrap();
    let st = client.energy("io.example.a").await.unwrap();
    assert_eq!((st.profile.as_str(), st.held), ("performance", true));
    assert!(!client.energy("io.example.b").await.unwrap().held);
    // Switching takes the new hold before dropping the old one: one hold remains.
    client
        .set_energy("io.example.a", "power-saver", "battery")
        .await
        .unwrap();
    assert_eq!(ppd.lock().holds.len(), 1);
    assert_eq!(ppd.active(), "power-saver");
    // A second plugin holds performance; power-saver still wins in the daemon, so the
    // read-back fails and no hold of b is left behind.
    let err = client
        .set_energy("io.example.b", "performance", "x")
        .await
        .unwrap_err();
    assert_eq!(err.code(), "EBUSY", "{err}");
    assert!(err.to_string().contains("io.example.a"), "{err}");
    assert_eq!(ppd.lock().holds.len(), 1);
    // balanced releases.
    client
        .set_energy("io.example.a", "balanced", "x")
        .await
        .unwrap();
    assert!(ppd.lock().holds.is_empty());
    assert_eq!(
        client.energy("io.example.a").await.unwrap().profile,
        "balanced"
    );

    // The user's own choice drops every hold; the client notices.
    client
        .set_energy("io.example.a", "performance", "x")
        .await
        .unwrap();
    ppd.lock().holds.clear();
    assert!(!client.energy("io.example.a").await.unwrap().held);
    client.release("io.example.a").await.unwrap();

    // Holds end with hostd's connection.
    client
        .set_energy("io.example.a", "performance", "x")
        .await
        .unwrap();
    assert_eq!(ppd.lock().holds.len(), 1);
    drop(client);
    drop(hostd);
    wait_until("holds released on disconnect", || {
        ppd.lock().holds.is_empty()
    })
    .await;

    // polkit refusal is ENOTSUP for hostd (SPEC §5.3), as its own variant.
    let client = PowerProfiles::with_connection(bus.connect().await);
    ppd.lock().deny_holds = true;
    let err = client
        .set_energy("io.example.a", "performance", "x")
        .await
        .unwrap_err();
    assert!(
        matches!(err, bathys_system::Error::NotAuthorized(_)),
        "{err}"
    );
    assert_eq!(err.code(), "ENOTSUP");
    ppd.lock().deny_holds = false;
    ppd.lock().degraded = "high-operating-temperature".into();
    assert_eq!(
        client
            .energy("io.example.a")
            .await
            .unwrap()
            .degraded
            .as_deref(),
        Some("high-operating-temperature")
    );
    client
        .set_energy("io.example.a", "power-saver", "x")
        .await
        .unwrap();
    client.release_all().await.unwrap();
    assert!(ppd.lock().holds.is_empty());
}

#[tokio::test]
async fn tuned_ppd_and_absent_daemon() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let client = PowerProfiles::with_connection(bus.connect().await);
    assert!(!client.probe().await.unwrap().present);
    assert_eq!(client.energy("p").await.unwrap_err().code(), "ENOTSUP");
    assert_eq!(
        client
            .set_energy("p", "performance", "x")
            .await
            .unwrap_err()
            .code(),
        "ENOTSUP"
    );
    client.release("p").await.unwrap();
    let daemon = bus.connect().await;
    let _ppd = bus_fakes::ppd::serve(&daemon, "tuned").await.unwrap();
    assert_eq!(
        client.probe().await.unwrap().daemon,
        Some(EnergyDaemon::TunedPpd)
    );
}

#[tokio::test]
async fn logind_reader() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let daemon = bus.connect().await;
    let fake = bus_fakes::logind::serve(&daemon, 1000).await.unwrap();
    let reader = bus.connect().await;
    let reader_name = reader.unique_name().unwrap().to_string();
    let logind = Logind::with_connection(reader);

    let s = logind.seat0_active_session().await.unwrap().unwrap();
    assert_eq!(
        (s.id.as_str(), s.uid, s.class.as_str(), s.state.as_str()),
        ("2", 1000, "user", "active")
    );
    assert!(s.active && !s.remote);
    let st = logind.status(1000).await.unwrap();
    assert!(st.present && st.provider_would_authorize);
    assert_eq!(st.user_display.as_ref().map(|d| d.id.as_str()), Some("2"));
    assert!(!logind.status(1001).await.unwrap().provider_would_authorize);
    assert_eq!(logind.user_display(1001).await.unwrap(), None);

    // A greeter on seat0, then no active session at all.
    fake.lock().sessions.get_mut("2").unwrap().class = "greeter".into();
    assert!(!logind.status(1000).await.unwrap().provider_would_authorize);
    fake.lock().active = None;
    assert_eq!(logind.seat0_active_session().await.unwrap(), None);

    // A second, remote session of the same user becomes active.
    {
        let mut l = fake.lock();
        let mut ssh = bus_fakes::logind::FakeSession::user("c3", 1000);
        ssh.remote = true;
        l.sessions.insert("c3".into(), ssh);
        l.active = Some("c3".into());
    }
    fake.sync().await.unwrap();
    let s = logind.seat0_active_session().await.unwrap().unwrap();
    assert!(s.remote && !s.authorizes(1000));

    // PrepareForSleep. Any other connection can send the same signal, unicast to the reader
    // (delivered whatever the match rules say) or broadcast: only logind's own counts.
    let mut events = logind.sleep_events().await.unwrap();
    let forger = bus.connect().await;
    for dest in [Some(reader_name.as_str()), None] {
        forger
            .emit_signal(
                dest,
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
                "PrepareForSleep",
                &(false,),
            )
            .await
            .unwrap();
    }
    fake.prepare_for_sleep(true).await.unwrap();
    fake.prepare_for_sleep(false).await.unwrap();
    let got: Vec<SleepEvent> = tokio::time::timeout(Duration::from_secs(5), async {
        vec![events.next().await.unwrap(), events.next().await.unwrap()]
    })
    .await
    .unwrap();
    assert_eq!(got, [SleepEvent::Suspending, SleepEvent::Resumed]);

    // No logind on the bus: present false, not an error.
    let Some(empty) = PrivateBus::start() else {
        return;
    };
    let st = Logind::with_connection(empty.connect().await)
        .status(1000)
        .await
        .unwrap();
    assert!(!st.present && !st.provider_would_authorize);
}

/// The D-Bus fake exports exactly `schemas/hw1.xml`: every interface, member, type,
/// direction, access and const annotation, and nothing else on the Hw1 interfaces.
#[tokio::test]
async fn hw1_fake_matches_the_schema() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let provider = bus.connect().await;
    bus_fakes::hw1::serve(&provider, FakeHw1::oxp3())
        .await
        .unwrap();
    let c = bus.connect().await;
    let intro = |path: &'static str| {
        let c = c.clone();
        async move {
            zbus::fdo::IntrospectableProxy::builder(&c)
                .destination("io.github.featherwolf.Bathysphere.Hw1")
                .unwrap()
                .path(path)
                .unwrap()
                .build()
                .await
                .unwrap()
                .introspect()
                .await
                .unwrap()
        }
    };
    let main = intro("/io/github/featherwolf/Bathysphere/Hw1").await;
    let child = intro("/io/github/featherwolf/Bathysphere/Hw1/SteamOSManager").await;
    let checks = schema::check_introspection(&main, Some(&child));
    assert_eq!(checks.len(), 13);
    for c in &checks {
        assert!(c.present && c.problems.is_empty(), "{c:?}");
    }
    // Exact: count members per interface in both documents.
    let count = |xml: &str, iface: &str| {
        let start = xml.find(&format!("<interface name=\"{iface}\"")).unwrap();
        let end = start + xml[start..].find("</interface>").unwrap();
        let body = &xml[start..end];
        ["<method ", "<signal ", "<property "]
            .iter()
            .map(|t| body.matches(t).count())
            .sum::<usize>()
    };
    let (names, remotes) = schema::interface_names();
    let mut total = 0;
    for n in &names {
        let (want, got) = (count(schema::HW1_XML, n), count(&main, n));
        assert_eq!(want, got, "{n}");
        total += got;
    }
    for n in &remotes {
        let (want, got) = (count(schema::HW1_XML, n), count(&child, n));
        assert_eq!(want, got, "{n}");
        total += got;
    }
    assert_eq!(total, 60);
    assert!(main.contains("<node name=\"SteamOSManager\""), "{main}");
}

#[tokio::test]
async fn hw1_client_against_the_fake() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let provider = bus.connect().await;
    let fake = FakeHw1::oxp3();
    bus_fakes::hw1::serve(&provider, fake.clone())
        .await
        .unwrap();
    let hostd = bus.connect().await;
    let hw = Hw1Client::with_connection(hostd.clone());

    // Probe: identity, knobs, schema, remotes.
    let p = hw.probe().await.unwrap();
    assert!(p.present);
    assert_eq!(p.api_version, Some(1));
    assert_eq!(p.device_id.as_deref(), Some("onexplayer-3"));
    assert_eq!(p.knobs, KNOBS.map(String::from).to_vec());
    assert!(p.problems.is_empty(), "{:?}", p.problems);
    assert!(p.bounds_warnings.is_empty(), "{:?}", p.bounds_warnings);
    assert_eq!(p.remotes.len(), 4);
    assert!(
        p.remotes.iter().all(|r| r.owned && r.same_owner),
        "{:?}",
        p.remotes
    );
    assert_eq!(p.state(|_, _| false), Some(ProviderState::Ok));

    let mut changes = hw.changes().await.unwrap();

    // Boost: validated against the published bounds first; nothing sent when out of range.
    let b = hw.boost().await.unwrap();
    assert_eq!(
        (b.mode.as_str(), b.effective, b.min, b.max),
        ("firmware", 52, 5, 52)
    );
    for bad in [
        BoostSet {
            mode: "manual".into(),
            watts: Some(53),
            offset_w: None,
        },
        BoostSet {
            mode: "manual".into(),
            watts: Some(u32::MAX),
            offset_w: None,
        },
        BoostSet {
            mode: "follow".into(),
            watts: Some(40),
            offset_w: None,
        },
        BoostSet {
            mode: "turbo".into(),
            watts: None,
            offset_w: None,
        },
    ] {
        assert_eq!(
            hw.set_boost(&bad).await.unwrap_err().code(),
            "EINVAL",
            "{bad:?}"
        );
    }
    assert!(fake.writes().is_empty());
    let eff = hw
        .set_boost(&BoostSet {
            mode: "manual".into(),
            watts: Some(40),
            offset_w: None,
        })
        .await
        .unwrap();
    assert_eq!(eff, 40);
    let d = hw.describe("boost").await.unwrap();
    assert_eq!(
        d.lease.as_deref(),
        Some(hostd.unique_name().unwrap().as_str())
    );
    assert_eq!(d.effective, Some(serde_json::json!(40)));
    assert_eq!(hw.describe("nope").await.unwrap_err().code(), "EINVAL");

    // Another connection is refused while hostd holds the lease.
    let other = Hw1Client::with_connection(bus.connect().await);
    let err = other
        .set_boost(&BoostSet {
            mode: "manual".into(),
            watts: Some(30),
            offset_w: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err.code(), "EBUSY");
    assert!(err.to_string().contains("lease:"), "{err}");
    assert_eq!(
        other
            .take_control(&["boost".into()])
            .await
            .unwrap_err()
            .code(),
        "EBUSY"
    );

    // EPP, CPU limits, SoC, GPU range, fan, charge behaviour, package power.
    let e = hw.epp().await.unwrap();
    assert_eq!(e.types, ["all", "p", "e", "lpe"]);
    let all: BTreeMap<String, String> = [("all".to_string(), "power".to_string())].into();
    hw.set_epp(&all).await.unwrap();
    assert!(hw
        .epp()
        .await
        .unwrap()
        .by_type
        .values()
        .all(|v| v == "power"));
    let mixed: BTreeMap<String, String> = [
        ("all".to_string(), "power".to_string()),
        ("p".to_string(), "power".to_string()),
    ]
    .into();
    assert_eq!(hw.set_epp(&mixed).await.unwrap_err().code(), "EINVAL");
    let floor = CpuLimitsSet {
        min_perf_pct: Some(40),
        ..Default::default()
    };
    let err = hw.set_cpu_limits(&floor).await.unwrap_err();
    assert_eq!(
        (err.code(), err.to_string().contains("battery")),
        ("EBUSY", true)
    );
    fake.set_ac(true);
    hw.set_cpu_limits(&CpuLimitsSet {
        max_perf_pct: Some(80),
        min_perf_pct: Some(40),
        core_type_max_mhz: Some([("p".to_string(), 3000)].into()),
    })
    .await
    .unwrap();
    let cl = hw.cpu_limits().await.unwrap();
    assert_eq!(
        (cl.max_perf_pct, cl.min_perf_pct, cl.core_type_max_mhz["p"]),
        (80, 40, 3000)
    );
    assert_eq!(cl.core_type_range["e"], [400, 3800]);
    assert_eq!(
        hw.set_cpu_limits(&CpuLimitsSet {
            max_perf_pct: Some(29),
            ..Default::default()
        })
        .await
        .unwrap_err()
        .code(),
        "EINVAL"
    );
    hw.set_soc_balance(4, 1).await.unwrap();
    assert_eq!(hw.soc_balance().await.unwrap().balance, 4);
    assert_eq!(hw.set_soc_balance(6, 0).await.unwrap_err().code(), "EINVAL");
    hw.set_gpu_range(300, 1500).await.unwrap();
    let g = hw.gpu_range().await.unwrap();
    assert_eq!(
        (g.min_mhz, g.max_mhz, g.floor_mhz, g.ceil_mhz),
        (300, 1500, 100, 2300)
    );
    assert_eq!(
        hw.set_gpu_range(1600, 1500).await.unwrap_err().code(),
        "EINVAL"
    );
    hw.set_fan("max").await.unwrap();
    assert_eq!(hw.fan().await.unwrap().modes, ["auto", "quiet", "max"]);
    assert_eq!(hw.set_fan("turbo").await.unwrap_err().code(), "EINVAL");
    let cb = hw.charge_behaviour().await.unwrap();
    assert_eq!(cb.available, ["auto", "inhibit-charge-awake"]);
    hw.set_charge_behaviour("inhibit-charge-awake")
        .await
        .unwrap();
    assert_eq!(
        hw.set_charge_behaviour("inhibit-charge")
            .await
            .unwrap_err()
            .code(),
        "EINVAL"
    );
    assert_eq!(hw.package_power().await.unwrap().watts(), 4.2);

    // Changed signals arrive.
    let first = tokio::time::timeout(Duration::from_secs(5), changes.next())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (first.knob.as_str(), first.reason.as_str()),
        ("boost", "set")
    );

    // Error mapping (§11.5 table).
    fake.set_authorized(false);
    let err = hw.set_fan("quiet").await.unwrap_err();
    assert_eq!(err.code(), "EBUSY");
    assert!(err.to_string().contains("session not active"), "{err}");
    fake.set_authorized(true);
    fake.drop_writes("socBalance", true);
    let err = hw.set_soc_balance(2, 0).await.unwrap_err();
    assert!(
        err.code() == "EBUSY" && err.to_string().contains("not applied"),
        "{err}"
    );
    fake.set_busy("gpuRange", Some("powerstation"));
    let err = hw.set_gpu_range(200, 1000).await.unwrap_err();
    assert_eq!(
        (err.code(), err.to_string().contains("powerstation")),
        ("EBUSY", true)
    );
    fake.set_unavailable("fan", Some("kernel"));
    assert_eq!(hw.set_fan("auto").await.unwrap_err().code(), "ENOTSUP");
    fake.set_unavailable("chargeBehaviour", Some("disabled"));
    let err = hw.set_charge_behaviour("auto").await.unwrap_err();
    assert_eq!(err.code(), "ENOTSUP");
    let p = hw.probe().await.unwrap();
    assert_eq!(p.unavailable.get("fan").map(String::as_str), Some("kernel"));
    assert!(!p.knobs.contains(&"fan".to_string()));

    // Release: invalid ids refused; held knobs return to defaults.
    assert_eq!(
        hw.release(&["tdp".into()]).await.unwrap_err().code(),
        "EINVAL"
    );
    hw.release(&["boost".into()]).await.unwrap();
    assert_eq!(hw.boost().await.unwrap().mode, "firmware");
    hw.release(&[]).await.unwrap();
    assert!(fake.lease_holder("gpuRange").is_none());
    assert_eq!(hw.take_control(&[]).await.unwrap_err().code(), "EINVAL");

    // A lease ends with hostd's connection.
    hw.set_gpu_range(200, 1000).await.unwrap_err(); // still busy (powerstation)
    fake.set_busy("gpuRange", None);
    hw.set_gpu_range(200, 1000).await.unwrap();
    // Every handle on hostd's connection goes (the signal stream holds one too).
    drop(changes);
    drop(hw);
    drop(hostd);
    wait_until("lease released on disconnect", || {
        fake.lease_holder("gpuRange").is_none()
    })
    .await;
    assert_eq!(fake.gpu_range_state().min_mhz, 100);
}

#[tokio::test]
async fn unrecognised_or_revoked_providers_are_not_used() {
    // The fake keeps its connection (and so its names) for the bus's lifetime: one bus each.
    for (fake, why) in [
        (
            FakeHw1::oxp3().with_identity(2, "fake-hw", "1.0.0", "onexplayer-3"),
            "ApiVersion",
        ),
        (
            FakeHw1::oxp3().with_identity(1, "fake-hw", "1.0.0", "steam-deck"),
            "device table",
        ),
        (
            FakeHw1::oxp3().with_identity(1, "Fake HW", "1.0.0", "onexplayer-3"),
            "ProviderName",
        ),
        (
            FakeHw1::oxp3().with_identity(1, "fake-hw", "one", "onexplayer-3"),
            "semver",
        ),
    ] {
        let Some(bus) = PrivateBus::start() else {
            return;
        };
        let provider = bus.connect().await;
        bus_fakes::hw1::serve(&provider, fake).await.unwrap();
        let hw = Hw1Client::with_connection(bus.connect().await);
        let p = hw.probe().await.unwrap();
        assert_eq!(
            p.state(|_, _| false),
            Some(ProviderState::Unrecognised),
            "{why}"
        );
        let err = hw.boost().await.unwrap_err();
        assert_eq!(err.code(), "ENOTSUP");
        assert!(err.to_string().contains(why), "{err}");
    }
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let provider = bus.connect().await;
    bus_fakes::hw1::serve(&provider, FakeHw1::oxp3())
        .await
        .unwrap();
    let hw = Hw1Client::with_connection(bus.connect().await)
        .with_revocation(Arc::new(|n, v| n == "fake-hw" && v == "1.0.0"));
    assert_eq!(
        hw.probe()
            .await
            .unwrap()
            .state(|n, v| n == "fake-hw" && v == "1.0.0"),
        Some(ProviderState::Revoked)
    );
    let err = hw.fan().await.unwrap_err();
    assert!(
        err.code() == "ENOTSUP" && err.to_string().contains("revoked"),
        "{err}"
    );
    // No provider at all.
    let Some(empty) = PrivateBus::start() else {
        return;
    };
    let hw = Hw1Client::with_connection(empty.connect().await);
    assert!(!hw.probe().await.unwrap().present);
    assert_eq!(hw.boost().await.unwrap_err().code(), "ENOTSUP");
}

#[tokio::test]
async fn hardware_health_from_all_backends() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let services = bus.connect().await;
    let fake = FakeHw1::oxp3();
    fake.set_unavailable("fan", Some("kernel"));
    fake.set_unavailable("boost", Some("grants"));
    bus_fakes::hw1::serve(&services, fake.clone())
        .await
        .unwrap();
    let ppd_conn = bus.connect().await;
    bus_fakes::ppd::serve(&ppd_conn, "multiple").await.unwrap();
    let logind_conn = bus.connect().await;
    bus_fakes::logind::serve(&logind_conn, 1000).await.unwrap();
    let _powerstation = zbus::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .name("org.shadowblip.PowerStation")
        .unwrap()
        .build()
        .await
        .unwrap();

    let som = FakeHardware::empty()
        .with_tdp(TdpState {
            watts: 15,
            min: 5,
            max: 35,
        })
        .relay(
            HwInterface::TdpLimit1,
            Some("io.github.featherwolf.Bathysphere.Hw1.TdpLimit1"),
        );
    let system = bus.connect().await;
    let energy = PowerProfiles::with_connection(system.clone());
    let hw1 = Hw1Client::with_connection(system.clone());
    let logind = Logind::with_connection(system.clone());
    let proc_dir = tempfile::tempdir().unwrap();
    let revoked = |_: &str, _: &str| false;
    let h = hardware_health(HealthSources {
        steamos_manager: &som,
        energy: &energy,
        hw1: &hw1,
        logind: Some(&logind),
        system: Some(&system),
        uid: 1001,
        proc_root: proc_dir.path(),
        is_revoked: &revoked,
    })
    .await;
    let j = serde_json::to_value(&h).unwrap();
    assert_eq!(j["steamosManager"], "present");
    assert_eq!(
        j["interfaces"],
        serde_json::json!([{"name": "TdpLimit1", "backend": "remote",
                            "owner": "io.github.featherwolf.Bathysphere.Hw1.TdpLimit1"}])
    );
    assert_eq!(j["ppd"], "present");
    assert_eq!(j["ppdDaemon"], "ppd");
    assert_eq!(j["provider"]["state"], "grants-missing");
    assert_eq!(j["provider"]["grants"], "partial");
    assert_eq!(j["provider"]["device"], "onexplayer-3");
    assert_eq!(
        j["daemons"][0],
        serde_json::json!({"name": "powerstation", "present": true, "authenticated": false})
    );
    assert_eq!(j["daemons"][1]["present"], false);
    // uid 1001 is not seat0's user: health says a provider would refuse hostd.
    assert_eq!(j["session"]["providerWouldAuthorize"], false);
    assert!(
        h.warnings.iter().any(|w| w.contains("will refuse hostd")),
        "{:?}",
        h.warnings
    );
}
