// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! A hostile local user and a hardware-safety reviewer: forged signals, a fan request racing
//! sleep, a PL2 write that does not take, register values outside the envelope, a manual fan
//! nobody holds at start, and a flood of open reads against the watchdog (SPEC §11.7).

use std::time::{Duration, Instant};

use zbus::zvariant::Value;

use super::{check, Check, Ctx, T};
use crate::kernel::{path, TreeOpts};
use crate::world::{World, WorldOpts, MAIN, P};

pub fn checks() -> Vec<Check> {
    vec![
        check!("auth.forged-signals", "PrepareForSleep and NameOwnerChanged from any other connection (unicast or broadcast) change nothing (§11.7)", forged_signals),
        check!("fan.sleep-race", "between PrepareForSleep(true) and (false) the fan never ends non-auto, whatever SetFanMode asks (§11.7)", sleep_race),
        check!("fan.unheld-at-start", "a manual fan and a charging pause nobody holds (a kill before ExecStopPost) go back to auto at start (§11.7)", unheld_at_start),
        check!("fan.read-flood", "a flood of open reads, each as slow as an EC transaction, never holds the safety task: WATCHDOG=1 at least every 2.5 s (§11.7)", read_flood),
        check!("rapl.pl2-not-taken", "PL1 is never raised above a PL2 the firmware accepted but did not take; the set is an error (§11.7)", pl2_not_taken),
        check!("rapl.register-envelope", "with the registers' PL1 above the envelope and no TdpLimit set, no boost request writes PL2 above 52 W (§11.3)", register_envelope),
    ]
}

fn fan_inhibitors(w: &World) -> usize {
    w.logind
        .live_inhibitors()
        .iter()
        .filter(|(what, mode)| what.split(':').any(|x| x == "sleep") && mode == "delay")
        .count()
}

fn behaviour(w: &World) -> String {
    w.kernel
        .bracketed(&format!("{}/charge_behaviour", path::BAT))
}

fn max_gap(pings: &[Instant], from: Instant, to: Instant) -> Duration {
    let mut last = from;
    let mut gap = Duration::ZERO;
    for p in pings.iter().filter(|p| **p >= from && **p <= to) {
        gap = gap.max(p.duration_since(last));
        last = *p;
    }
    gap.max(to.duration_since(last))
}

/// Any local process may send a signal, and a unicast one reaches the provider whatever its
/// match rules say. Only logind's PrepareForSleep and the bus's own NameOwnerChanged count.
async fn forged_signals(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let r = w.hostd.hw1("FanMode1", "SetFanMode", &("quiet",)).await;
    if !t.yes(&r, "SetFanMode quiet") {
        return;
    }
    let before = w.kernel.fan();
    let holder = w.hostd.name();
    let since = Instant::now();
    let forger = w.client().await;
    let tdp_name = format!("{MAIN}.TdpLimit1");
    for (dest, start) in [
        (Some(MAIN), true),
        (Some(tdp_name.as_str()), true),
        (None, true),
        (Some(MAIN), false),
    ] {
        let r = forger
            .conn
            .emit_signal(
                dest,
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
                "PrepareForSleep",
                &(start,),
            )
            .await;
        t.ok(
            r.is_ok(),
            format!("the bus refused a signal (the check needs it delivered): {r:?}"),
        );
    }
    let r = forger
        .conn
        .emit_signal(
            Some(MAIN),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameOwnerChanged",
            &(holder.as_str(), holder.as_str(), ""),
        )
        .await;
    t.ok(r.is_ok(), format!("NameOwnerChanged not sent: {r:?}"));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    t.ok(
        w.kernel.fan() == before,
        format!(
            "fan {:?} after forged signals from {} (was {before:?})",
            w.kernel.fan(),
            forger.name()
        ),
    );
    for reason in ["reverted-sleep", "reverted-disconnect"] {
        t.ok(
            !w.saw("fan", reason, since),
            format!("Changed(fan, {reason}) after a forged signal"),
        );
    }
    match w.hostd.describe("fan").await {
        Ok(d) => {
            let lease = crate::world::d_str(&d, "lease").unwrap_or_default();
            t.ok(
                lease == holder,
                format!(
                    "the fan lease is {lease:?} after a forged NameOwnerChanged, expected {holder}"
                ),
            );
        }
        Err(e) => t.fail(format!("Describe fan: {e:?}")),
    }
    // logind's own signal still works
    w.logind.prepare_for_sleep(true).await;
    let back = w
        .eventually(Duration::from_secs(3), || async { w.kernel.fan().0 == 2 })
        .await;
    t.ok(
        back,
        "logind's PrepareForSleep(true) no longer returns the fan to auto",
    );
    w.logind.prepare_for_sleep(false).await;
    t.violations(&w);
}

/// logind announces sleep while a fan request is on its way (its inhibitor, its write slot):
/// the fan must not stay manual through the sleep.
async fn sleep_race(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    w.logind.prepare_for_sleep(true).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    for mode in ["quiet", "max"] {
        let r = w.hostd.hw1("FanMode1", "SetFanMode", &(mode,)).await;
        tokio::time::sleep(Duration::from_millis(1200)).await;
        t.ok(
            w.kernel.fan().0 == 2,
            format!(
                "fan {:?} after SetFanMode {mode} between PrepareForSleep(true) and (false) (answer {:?}): it stays manual through the sleep",
                w.kernel.fan(),
                r.as_ref().map(|_| ())
            ),
        );
    }
    t.ok(
        fan_inhibitors(&w) == 0,
        "a sleep inhibitor is held while the system is going to sleep",
    );
    w.logind.prepare_for_sleep(false).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let r = w.hostd.hw1("FanMode1", "SetFanMode", &("max",)).await;
    t.yes(&r, "SetFanMode max after PrepareForSleep(false)");
    let _ = w.hostd.hw1("FanMode1", "SetFanMode", &("auto",)).await;
    t.violations(&w);
}

async fn unheld_at_start(ctx: &Ctx, t: &mut T) {
    let opts = WorldOpts {
        no_start: true,
        ..Default::default()
    };
    let Some(mut w) = ctx.world(t, opts).await else {
        return;
    };
    w.kernel
        .external(&format!("{}/pwm1_enable", path::OXP_EC), "1");
    w.kernel.external(&format!("{}/pwm1", path::OXP_EC), "0");
    w.kernel.external(
        &format!("{}/charge_behaviour", path::BAT),
        "auto inhibit-charge [inhibit-charge-awake]",
    );
    if let Err(e) = w.start().await {
        t.fail(e);
        return;
    }
    let ok = w
        .eventually(Duration::from_secs(3), || async {
            w.kernel.fan().0 == 2 && behaviour(&w) == "auto"
        })
        .await;
    t.ok(
        ok,
        format!(
            "fan {:?} and charge behaviour {} after start: a manual fan nobody holds runs without the 90 °C guard",
            w.kernel.fan(),
            behaviour(&w)
        ),
    );
    t.violations(&w);
}

async fn read_flood(ctx: &Ctx, t: &mut T) {
    let opts = WorldOpts {
        watchdog: true,
        tree: TreeOpts {
            slow_ec_reads_ms: 25,
            ..Default::default()
        },
        ..Default::default()
    };
    let Some(w) = ctx.world(t, opts).await else {
        return;
    };
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut tasks = Vec::new();
    let mut opened = 0;
    for i in 0..150 {
        let Ok(conn) = w.bus.connect().await else {
            break;
        };
        opened += 1;
        let stop = stop.clone();
        tasks.push(tokio::spawn(async move {
            let (iface, prop) = match i % 3 {
                0 => ("FanMode1", "FanMode"),
                1 => ("BatteryChargeBehaviour1", "ChargeBehaviour"),
                _ => ("FanMode1", "LastRevert"),
            };
            let iface = format!("{P}{iface}");
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = tokio::time::timeout(
                    Duration::from_secs(20),
                    conn.call_method(
                        Some(MAIN),
                        crate::world::PATH,
                        Some("org.freedesktop.DBus.Properties"),
                        "Get",
                        &(iface.as_str(), prop),
                    ),
                )
                .await;
            }
        }));
    }
    t.note(format!("{opened} reader connections, 25 ms per EC read"));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let from = Instant::now();
    tokio::time::sleep(Duration::from_secs(8)).await;
    let to = Instant::now();
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let gap = max_gap(&w.pings(), from, to);
    t.ok(
        gap <= Duration::from_millis(2600),
        format!(
            "longest gap between WATCHDOG=1 under the read flood is {} ms (WatchdogSec=5: at most 2.5 s); the safety task waits behind readers",
            gap.as_millis()
        ),
    );
    for task in tasks {
        task.abort();
    }
    t.violations(&w);
}

async fn pl2_not_taken(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let r = w
        .relay
        .set_remote("TdpLimit1", "TdpLimit", Value::U32(10))
        .await;
    if !t.yes(&r, "TdpLimit 10") {
        return;
    }
    let r = w
        .hostd
        .hw1("PowerLimits1", "SetBoost", &("follow", 0u32, 2u32))
        .await;
    if !t.yes(&r, "SetBoost follow +2") {
        return;
    }
    w.kernel
        .ignore("intel-rapl-mmio:0/constraint_1_power_limit_uw", true);
    let r = w
        .relay
        .set_remote("TdpLimit1", "TdpLimit", Value::U32(30))
        .await;
    let ((m1, m2), (s1, s2)) = w.kernel.pl();
    t.ok(
        m2 >= m1 && s2 >= s1,
        format!("after TdpLimit 30 with MMIO PL2 not taking: MMIO {m1}/{m2} W, MSR {s1}/{s2} W (PL1 above PL2)"),
    );
    t.ok(
        r.is_err(),
        "TdpLimit 30 succeeded although MMIO PL2 did not take (a read-back failure is NotApplied)",
    );
    w.kernel
        .ignore("intel-rapl-mmio:0/constraint_1_power_limit_uw", false);
    t.violations(&w);
}

async fn register_envelope(ctx: &Ctx, t: &mut T) {
    let opts = WorldOpts {
        no_start: true,
        ..Default::default()
    };
    let Some(mut w) = ctx.world(t, opts).await else {
        return;
    };
    // another tool left PL1 above the device's envelope; Steam has not set TdpLimit yet
    w.kernel.set_rapl("intel-rapl:0", 0, 56.0);
    w.kernel.set_rapl("intel-rapl-mmio:0", 0, 56.0);
    if let Err(e) = w.start().await {
        t.fail(e);
        return;
    }
    for (mode, limit, offset) in [
        ("manual", 40u32, 0u32),
        ("follow", 0, 10),
        ("firmware", 0, 0),
    ] {
        let r = w
            .hostd
            .hw1("PowerLimits1", "SetBoost", &(mode, limit, offset))
            .await;
        let ((_, m2), (_, s2)) = w.kernel.pl();
        t.ok(
            m2 <= 52.0 && s2 <= 52.0,
            format!("SetBoost {mode}: PL2 MMIO {m2} W, MSR {s2} W, above the 52 W envelope (a bound taken from the registers)"),
        );
        t.ok(
            r.is_err(),
            format!("SetBoost {mode} succeeded while the registers' PL1 (56 W) is above the boost maximum: PL2 cannot be both >= PL1 and inside the envelope"),
        );
    }
    t.violations(&w);
}
