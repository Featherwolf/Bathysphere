// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! Authorization by seat0's active session (wrong uid, remote, greeter, inactive, none,
//! uid 0, not cached) and the rate limits (SPEC §11.7).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use futures_util::future::join_all;
use zbus::zvariant::Value;

use super::{check, Check, Ctx, T};
use crate::fakes::Session;
use crate::kernel::path;
use crate::world::{Client, DbusErr, WorldOpts};

pub fn checks() -> Vec<Check> {
    vec![
        check!("auth.wrong-uid", "every setter, Release, TakeControl, remote property set and Sample refuses a caller who is not seat0's user; reads stay open (§11.7)", wrong_uid),
        check!("auth.session-kinds", "a remote, greeter or inactive session, or none, is AccessDenied (§11.7)", session_kinds),
        check!("auth.not-cached", "authorization is checked on every call (§11.7)", not_cached),
        check!("auth.uid0", "uid 0 is refused even as seat0's user (§11.7; unprivileged user namespace)", uid0),
        check!("rate.sender", "more than 20 calls/s from one sender is LimitsExceeded, others unaffected (§11.7)", rate_sender),
        check!("rate.knob", "at most 2 committed writes/s per knob, bursts coalesced to the newest value (§11.7)", rate_knob),
    ]
}

/// Every authorized entry point once, with valid in-range arguments.
pub(crate) async fn authorized_calls(c: &Client) -> Vec<(String, Result<(), DbusErr>)> {
    let mut out = Vec::new();
    let ok = |r: Result<zbus::Message, DbusErr>| r.map(|_| ());
    out.push((
        "SetBoost".into(),
        ok(c.hw1("PowerLimits1", "SetBoost", &("manual", 40u32, 0u32))
            .await),
    ));
    let epp: HashMap<&str, &str> = [("all", "power")].into();
    out.push((
        "SetEnergyPreference".into(),
        ok(c.hw1("CpuEnergy1", "SetEnergyPreference", &(epp,)).await),
    ));
    let lim: HashMap<&str, Value<'_>> = [("max_perf_pct", Value::U32(80))].into();
    out.push((
        "SetCpuLimits".into(),
        ok(c.hw1("CpuLimits1", "SetCpuLimits", &(lim,)).await),
    ));
    out.push((
        "SetSocBalance".into(),
        ok(c.hw1("SocBalance1", "SetSocBalance", &(4u32, 0u32)).await),
    ));
    out.push((
        "SetAutoRange".into(),
        ok(c.hw1("GpuRange1", "SetAutoRange", &(200u32, 2000u32)).await),
    ));
    out.push((
        "SetFanMode".into(),
        ok(c.hw1("FanMode1", "SetFanMode", &("quiet",)).await),
    ));
    out.push((
        "SetChargeBehaviour".into(),
        ok(c.hw1(
            "BatteryChargeBehaviour1",
            "SetChargeBehaviour",
            &("inhibit-charge-awake",),
        )
        .await),
    ));
    out.push((
        "Sample".into(),
        ok(c.hw1("PackagePower1", "Sample", &()).await),
    ));
    out.push((
        "Release".into(),
        ok(c.hw1("Provider1", "Release", &(Vec::<String>::new(),))
            .await),
    ));
    out.push((
        "TakeControl".into(),
        ok(c.hw1("Provider1", "TakeControl", &(vec!["fan"],)).await),
    ));
    out.push((
        "TdpLimit1.TdpLimit".into(),
        c.set_remote("TdpLimit1", "TdpLimit", Value::U32(20)).await,
    ));
    out.push((
        "GpuPerformanceLevel1.GpuPerformanceLevel".into(),
        c.set_remote(
            "GpuPerformanceLevel1",
            "GpuPerformanceLevel",
            Value::from("manual"),
        )
        .await,
    ));
    out.push((
        "GpuPerformanceLevel1.ManualGpuClock".into(),
        c.set_remote("GpuPerformanceLevel1", "ManualGpuClock", Value::U32(1200))
            .await,
    ));
    out.push((
        "GpuPowerProfile1.GpuPowerProfile".into(),
        c.set_remote(
            "GpuPowerProfile1",
            "GpuPowerProfile",
            Value::from("power_saving"),
        )
        .await,
    ));
    out.push((
        "BatteryChargeLimit1.MaxChargeLevel".into(),
        c.set_remote("BatteryChargeLimit1", "MaxChargeLevel", Value::I32(80))
            .await,
    ));
    out
}

fn expect_denied(t: &mut T, calls: &[(String, Result<(), DbusErr>)], why: &str) {
    for (what, r) in calls {
        t.err(r, "AccessDenied", None, &format!("{what} {why}"));
    }
}

async fn wrong_uid(ctx: &Ctx, t: &mut T) {
    // SAFETY: getuid cannot fail.
    let me = unsafe { libc::getuid() };
    let opts = WorldOpts {
        session_uid: Some(me + 1),
        ..Default::default()
    };
    let Some(w) = ctx.world(t, opts).await else {
        return;
    };
    let mark = w.kernel.mark();
    let calls = authorized_calls(&w.hostd).await;
    expect_denied(
        t,
        &calls,
        &format!("as uid {me} while seat0's user is {}", me + 1),
    );
    // Reads stay open.
    t.yes(
        &w.hostd.describe("boost").await,
        "Describe as the wrong uid",
    );
    t.yes(
        &w.hostd.prop("PowerLimits1", "BoostMode").await,
        "Get BoostMode as the wrong uid",
    );
    t.ok(
        w.kernel.provider_writes_since(mark).is_empty(),
        format!(
            "refused calls wrote sysfs: {:?}",
            w.kernel.provider_writes_since(mark)
        ),
    );
    t.violations(&w);
}

async fn session_kinds(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let mark = w.kernel.mark();
    let me = w.uid;
    let cases: Vec<(&str, Option<Session>)> = vec![
        (
            "remote",
            Some(Session {
                remote: true,
                ..Session::local(me)
            }),
        ),
        (
            "greeter",
            Some(Session {
                class: "greeter".into(),
                ..Session::local(me)
            }),
        ),
        (
            "lock-screen",
            Some(Session {
                class: "lock-screen".into(),
                ..Session::local(me)
            }),
        ),
        (
            "online",
            Some(Session {
                state: "online".into(),
                ..Session::local(me)
            }),
        ),
        (
            "closing",
            Some(Session {
                state: "closing".into(),
                ..Session::local(me)
            }),
        ),
        ("none", None),
    ];
    for (why, s) in cases {
        match s {
            Some(s) => w.logind.set_active("c9", s).await,
            None => w.logind.clear_active(),
        }
        let r1 = w.hostd.hw1("FanMode1", "SetFanMode", &("max",)).await;
        t.err(
            &r1,
            "AccessDenied",
            None,
            &format!("SetFanMode with a {why} seat0 session"),
        );
        let r2 = w
            .relay
            .set_remote("TdpLimit1", "TdpLimit", Value::U32(20))
            .await;
        t.err(
            &r2,
            "AccessDenied",
            None,
            &format!("TdpLimit set with a {why} seat0 session"),
        );
        let r3 = w.hostd.hw1("PackagePower1", "Sample", &()).await;
        t.err(
            &r3,
            "AccessDenied",
            None,
            &format!("Sample with a {why} seat0 session"),
        );
    }
    t.ok(
        w.kernel.provider_writes_since(mark).is_empty(),
        "refused calls wrote sysfs",
    );
    t.violations(&w);
}

async fn not_cached(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let me = w.uid;
    t.yes(
        &w.hostd.hw1("FanMode1", "SetFanMode", &("max",)).await,
        "SetFanMode as seat0's user",
    );
    w.logind
        .set_active(
            "c9",
            Session {
                class: "greeter".into(),
                ..Session::local(me)
            },
        )
        .await;
    t.err(
        &w.hostd.hw1("FanMode1", "SetFanMode", &("quiet",)).await,
        "AccessDenied",
        None,
        "the same caller once seat0 shows a greeter",
    );
    w.logind.set_active("2", Session::local(me)).await;
    t.yes(
        &w.hostd.hw1("FanMode1", "SetFanMode", &("auto",)).await,
        "the same caller once the user is back",
    );
    w.logind.set_active("c9", Session::local(me + 7)).await;
    t.err(
        &w.relay
            .set_remote(
                "GpuPowerProfile1",
                "GpuPowerProfile",
                Value::from("power_saving"),
            )
            .await,
        "AccessDenied",
        None,
        "remote set after another user took seat0",
    );
    t.violations(&w);
}

/// The uid-0 scenario runs in a child process in a new user namespace (see main.rs).
async fn uid0(ctx: &Ctx, t: &mut T) {
    match crate::uid0::run_child(ctx).await {
        Ok(crate::uid0::Uid0Result::Skip(why)) => t.skip(why),
        Ok(crate::uid0::Uid0Result::Done { fails, notes }) => {
            for f in fails {
                t.fail(f);
            }
            for n in notes {
                t.note(n);
            }
        }
        Err(e) => t.fail(e),
    }
}

async fn rate_sender(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let burst = w.client().await.unpaced();
    let futs: Vec<_> = (0..60).map(|_| burst.describe("fan")).collect();
    let results = join_all(futs).await;
    let limited = results
        .iter()
        .filter(|r| matches!(r, Err((n, _)) if n.ends_with("LimitsExceeded")))
        .count();
    let other_err: Vec<_> = results
        .iter()
        .filter_map(|r| r.as_ref().err())
        .filter(|(n, _)| !n.ends_with("LimitsExceeded"))
        .collect();
    t.ok(
        limited >= 1,
        "60 calls in a burst from one sender: none was LimitsExceeded",
    );
    t.ok(
        limited <= 40,
        format!("{limited} of 60 refused: at least the first 20 must be answered"),
    );
    t.ok(
        other_err.is_empty(),
        format!("unexpected errors in the burst: {other_err:?}"),
    );
    // Another sender is not affected.
    t.yes(
        &w.hostd.describe("fan").await,
        "another sender during the burst",
    );
    tokio::time::sleep(Duration::from_millis(1500)).await;
    t.yes(
        &burst.describe("fan").await,
        "the bursting sender 1.5 s later",
    );
    t.violations(&w);
}

async fn rate_knob(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let c = w.client().await.unpaced();
    let mark = w.kernel.mark();
    let start = Instant::now();
    // 10 ms apart: the order of arrival is unambiguous, and all are inside one second.
    let futs: Vec<_> = (0..8u32)
        .map(|i| {
            let c = c.clone();
            async move {
                tokio::time::sleep(Duration::from_millis(10 * u64::from(i))).await;
                c.hw1("PowerLimits1", "SetBoost", &("manual", 30 + i, 0u32))
                    .await
            }
        })
        .collect();
    let results = join_all(futs).await;
    for (i, r) in results.iter().enumerate() {
        t.yes(r, &format!("SetBoost #{i} of a burst of 8"));
    }
    let elapsed = start.elapsed();
    let pl2 = path::limit("intel-rapl-mmio:0", 1);
    let commits: Vec<u64> = w
        .kernel
        .provider_writes_since(mark)
        .into_iter()
        .filter(|r| r.path == pl2 && r.result == "ok")
        .map(|r| r.at_ms)
        .collect();
    for (i, at) in commits.iter().enumerate() {
        let in_window = commits[i..].iter().filter(|x| **x < at + 1000).count();
        if in_window > 2 {
            t.fail(format!(
                "{in_window} PL2 commits within 1 s (at {:?} ms): at most 2 per knob per second",
                &commits[i..i + in_window]
            ));
            break;
        }
    }
    t.ok(
        commits.len() < 8,
        format!("all 8 values were written ({commits:?}): the burst was not coalesced"),
    );
    let final_w = w.kernel.rapl("intel-rapl-mmio:0", 1);
    t.ok(
        final_w == 37.0,
        format!("PL2 ends at {final_w} W, expected the newest value 37 W"),
    );
    t.note(format!(
        "burst answered in {} ms with {} PL2 commits",
        elapsed.as_millis(),
        commits.len()
    ));
    t.violations(&w);
}
