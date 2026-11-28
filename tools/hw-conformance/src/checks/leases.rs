// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! Leases on the caller's unique bus name: Busy for others, default ends it, Release,
//! TakeControl, and the end of the holder's connection (hw1.xml common rules, SPEC §11.5).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use zbus::zvariant::Value;

use super::{check, Check, Ctx, T};
use crate::kernel::{path, POLICIES, RP0, RPN};
use crate::world::{d_str, World, WorldOpts};

pub fn checks() -> Vec<Check> {
    vec![
        check!("lease.busy", "a leased knob held by another connection is Busy \"lease:<name>\"; setting the default ends the lease (hw1.xml)", busy),
        check!("lease.release", "Release restores defaults of the caller's knobs only; non-leased ids are InvalidArgs (hw1.xml Provider1.Release)", release),
        check!("lease.disconnect", "every knob returns to its default when the holder's name vanishes (reverted-disconnect)", disconnect),
        check!("lease.take-control", "TakeControl needs a knob, refuses another's lease, validates ids (hw1.xml Provider1.TakeControl)", take_control),
    ]
}

async fn lease_of(w: &World, knob: &str) -> Option<String> {
    w.hostd
        .describe(knob)
        .await
        .ok()
        .and_then(|d| d_str(&d, "lease"))
}

async fn busy(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let a = &w.hostd;
    let b = w.client().await;
    t.yes(
        &a.hw1("FanMode1", "SetFanMode", &("max",)).await,
        "A: SetFanMode max",
    );
    t.ok(
        lease_of(&w, "fan").await.as_deref() == Some(a.name().as_str()),
        format!(
            "fan lease {:?}, expected A {}",
            lease_of(&w, "fan").await,
            a.name()
        ),
    );
    let r = b.hw1("FanMode1", "SetFanMode", &("quiet",)).await;
    t.err(
        &r,
        "Busy",
        Some(&format!("lease:{}", a.name())),
        "B: SetFanMode quiet while A holds the fan",
    );
    t.ok(
        w.kernel.fan_mode() == "max",
        "B's refused call changed the fan",
    );
    // Other knobs are free.
    t.yes(
        &b.hw1("SocBalance1", "SetSocBalance", &(4u32, 0u32)).await,
        "B: SetSocBalance while A holds only the fan",
    );
    t.yes(
        &a.hw1("FanMode1", "SetFanMode", &("auto",)).await,
        "A: SetFanMode auto",
    );
    t.ok(
        lease_of(&w, "fan").await.as_deref() == Some(""),
        format!(
            "fan lease {:?} after auto, expected \"\"",
            lease_of(&w, "fan").await
        ),
    );
    t.yes(
        &b.hw1("FanMode1", "SetFanMode", &("quiet",)).await,
        "B: SetFanMode quiet once A set auto",
    );
    t.ok(
        lease_of(&w, "fan").await.as_deref() == Some(b.name().as_str()),
        "the fan lease did not move to B",
    );
    t.yes(
        &b.hw1("FanMode1", "SetFanMode", &("auto",)).await,
        "B: SetFanMode auto",
    );
    t.violations(&w);
}

async fn release(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let a = &w.hostd;
    let b = w.client().await;
    t.yes(
        &a.hw1("PowerLimits1", "SetBoost", &("manual", 40u32, 0u32))
            .await,
        "SetBoost manual 40",
    );
    let since = Instant::now();
    t.yes(
        &a.hw1("Provider1", "Release", &(vec!["boost"],)).await,
        "Release([boost])",
    );
    t.ok(
        w.kernel.pl().0 .1 == 52.0 && w.kernel.pl().1 .1 == 52.0,
        format!(
            "after Release, PL2 {:?}, expected the default 52 W",
            w.kernel.pl()
        ),
    );
    t.ok(
        lease_of(&w, "boost").await.as_deref() == Some(""),
        "boost still leased after Release",
    );
    let saw = w
        .eventually(Duration::from_secs(2), || async {
            w.saw("boost", "released", since)
        })
        .await;
    t.ok(saw, "no Changed(boost, released)");
    for bad in [vec!["tdp"], vec!["bogus"], vec!["fan", "packagePower"]] {
        let r = a.hw1("Provider1", "Release", &(bad.clone(),)).await;
        t.err(&r, "InvalidArgs", None, &format!("Release({bad:?})"));
    }
    t.yes(
        &a.hw1("FanMode1", "SetFanMode", &("max",)).await,
        "SetFanMode max",
    );
    t.yes(
        &a.hw1(
            "BatteryChargeBehaviour1",
            "SetChargeBehaviour",
            &("inhibit-charge-awake",),
        )
        .await,
        "SetChargeBehaviour inhibit-charge-awake",
    );
    // Another connection's Release skips knobs it does not hold.
    t.yes(
        &b.hw1("Provider1", "Release", &(vec!["fan"],)).await,
        "B: Release([fan]) of A's fan",
    );
    t.ok(w.kernel.fan_mode() == "max", "B's Release changed A's fan");
    t.yes(
        &a.hw1("Provider1", "Release", &(Vec::<String>::new(),))
            .await,
        "Release([])",
    );
    t.ok(
        w.kernel.fan().0 == 2,
        format!(
            "fan {:?} after Release([]), expected auto (2)",
            w.kernel.fan()
        ),
    );
    t.ok(
        w.kernel
            .bracketed(&format!("{}/charge_behaviour", path::BAT))
            == "auto",
        "charge behaviour not auto after Release([])",
    );
    t.violations(&w);
}

async fn disconnect(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    {
        let a = w.client().await;
        t.yes(
            &a.hw1("PowerLimits1", "SetBoost", &("manual", 45u32, 0u32))
                .await,
            "SetBoost manual 45",
        );
        let m: HashMap<&str, &str> = [("all", "power")].into();
        t.yes(
            &a.hw1("CpuEnergy1", "SetEnergyPreference", &(m,)).await,
            "SetEnergyPreference all power",
        );
        let l: HashMap<&str, Value<'_>> = [("max_perf_pct", Value::U32(60))].into();
        t.yes(
            &a.hw1("CpuLimits1", "SetCpuLimits", &(l,)).await,
            "SetCpuLimits max 60",
        );
        t.yes(
            &a.hw1("SocBalance1", "SetSocBalance", &(4u32, 1u32)).await,
            "SetSocBalance(4, 1)",
        );
        t.yes(
            &a.hw1("GpuRange1", "SetAutoRange", &(300u32, 1500u32)).await,
            "SetAutoRange(300, 1500)",
        );
        t.yes(
            &a.hw1("FanMode1", "SetFanMode", &("max",)).await,
            "SetFanMode max",
        );
        t.yes(
            &a.hw1(
                "BatteryChargeBehaviour1",
                "SetChargeBehaviour",
                &("inhibit-charge-awake",),
            )
            .await,
            "SetChargeBehaviour inhibit-charge-awake",
        );
        // A goes away here.
    }
    let since = Instant::now();
    let k = &w.kernel;
    let ok = w
        .eventually(Duration::from_secs(5), || async {
            let ((_, m2), (_, s2)) = k.pl();
            m2 == 52.0
                && s2 == 52.0
                && k.fan().0 == 2
                && k.bracketed(&format!("{}/charge_behaviour", path::BAT)) == "auto"
                && k.gpu() == (RPN, RP0)
                && k.read(&format!("{}/max_perf_pct", path::PSTATE)).as_deref() == Some("100")
                && k.read(&format!("{}/slider_offset", path::SOC)).as_deref() == Some("00")
                && (0..POLICIES.len()).all(|i| {
                    k.read(&format!(
                        "{}/policy{i}/energy_performance_preference",
                        path::CPUFREQ
                    ))
                    .as_deref()
                        == Some("balance_performance")
                })
        })
        .await;
    t.ok(
        ok,
        format!(
            "5 s after the holder disconnected: PL {:?}, fan {:?}, behaviour {}, GPU {:?}, max_perf {:?}, offset {:?}, epp0 {:?}",
            k.pl(),
            k.fan(),
            k.bracketed(&format!("{}/charge_behaviour", path::BAT)),
            k.gpu(),
            k.read(&format!("{}/max_perf_pct", path::PSTATE)),
            k.read(&format!("{}/slider_offset", path::SOC)),
            k.read(&format!("{}/policy0/energy_performance_preference", path::CPUFREQ))
        ),
    );
    for knob in ["boost", "fan", "chargeBehaviour"] {
        let saw = w.saw(knob, "reverted-disconnect", since);
        t.ok(saw, format!("no Changed({knob}, reverted-disconnect)"));
    }
    let lr: Option<String> = w.hostd.prop_as("FanMode1", "LastRevert").await;
    t.ok(
        lr.as_deref() == Some("disconnect"),
        format!("LastRevert {lr:?}, expected \"disconnect\""),
    );
    t.violations(&w);
}

async fn take_control(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let a = &w.hostd;
    let b = w.client().await;
    t.yes(
        &a.hw1("FanMode1", "SetFanMode", &("max",)).await,
        "A: SetFanMode max",
    );
    let r = b.hw1("Provider1", "TakeControl", &(vec!["fan"],)).await;
    t.err(
        &r,
        "Busy",
        Some("lease:"),
        "B: TakeControl([fan]) while A holds it",
    );
    let r = a
        .hw1("Provider1", "TakeControl", &(Vec::<String>::new(),))
        .await;
    t.err(&r, "InvalidArgs", None, "TakeControl([])");
    let r = a.hw1("Provider1", "TakeControl", &(vec!["bogus"],)).await;
    t.err(&r, "InvalidArgs", None, "TakeControl([bogus])");
    t.yes(
        &a.hw1("Provider1", "TakeControl", &(vec!["fan"],)).await,
        "A: TakeControl([fan]) of its own lease",
    );
    t.yes(
        &a.hw1("FanMode1", "SetFanMode", &("auto",)).await,
        "A: SetFanMode auto",
    );
    t.violations(&w);
}
