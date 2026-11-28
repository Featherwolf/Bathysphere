// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! RAPL: Steam's sustained limit through the TdpLimit1 remote, boost modes, read-back and
//! tolerances, locked constraints (SPEC §11.6, §11.7).

use std::time::{Duration, Instant};

use zbus::zvariant::Value;

use super::{check, Check, Ctx, T};
use crate::kernel::path;
use crate::supervise::Mode;
use crate::world::{d_bool, d_str, World, WorldOpts};

pub fn checks() -> Vec<Check> {
    vec![
        check!("rapl.sustained", "TdpLimit writes both package zones (MMIO first), raises PL2 first above it, reads back (§11.6, §11.7)", sustained),
        check!("rapl.boost-modes", "SetBoost firmware/follow/manual and follow recomputed on Steam's PL1 (hw1.xml PowerLimits1)", boost_modes),
        check!("rapl.readback", "a write that does not take is NotApplied naming the value; 250 mW tolerance (§11.7)", readback),
        check!("rapl.locked", "a constraint that refuses with EACCES is Locked and the knob unavailable (hw1.xml Error.Locked)", locked),
    ]
}

/// Index of the first provider write to `rel` with `data` after `mark`.
pub(crate) fn first_write(w: &World, mark: usize, rel: &str) -> Option<usize> {
    w.kernel
        .provider_writes_since(mark)
        .iter()
        .position(|r| r.path == rel && r.result == "ok")
}

async fn set_tdp(t: &mut T, w: &World, watts: u32) -> bool {
    let r = w
        .relay
        .set_remote("TdpLimit1", "TdpLimit", Value::U32(watts))
        .await;
    t.yes(&r, &format!("TdpLimit = {watts}"))
}

async fn sustained(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let mmio = path::limit("intel-rapl-mmio:0", 0);
    let msr = path::limit("intel-rapl:0", 0);
    let mark = w.kernel.mark();
    if set_tdp(t, &w, 15).await {
        let ((m1, _), (s1, _)) = w.kernel.pl();
        t.ok(
            m1 == 15.0 && s1 == 15.0,
            format!("after TdpLimit 15: PL1 MMIO {m1} W, MSR {s1} W; both zones must hold it"),
        );
        match (first_write(&w, mark, &mmio), first_write(&w, mark, &msr)) {
            (Some(a), Some(b)) => {
                t.ok(
                    a < b,
                    "PL1 was written to the MSR zone before the MMIO zone",
                );
            }
            other => t.fail(format!("PL1 writes not seen on both zones: {other:?}")),
        }
        let got = w
            .relay
            .get_remote("TdpLimit1", "TdpLimit")
            .await
            .ok()
            .and_then(|v| u32::try_from(v).ok());
        t.ok(
            got == Some(15),
            format!("TdpLimit reads {got:?} after setting 15"),
        );
    }
    // Equal value: only re-checks.
    let before = w.kernel.pl();
    set_tdp(t, &w, 15).await;
    t.ok(
        w.kernel.pl() == before,
        "writing the held TdpLimit again changed the limits",
    );
    // Raising PL1 above a manual PL2 raises PL2 first.
    let r = w
        .hostd
        .hw1("PowerLimits1", "SetBoost", &("manual", 20u32, 0u32))
        .await;
    t.yes(&r, "SetBoost manual 20");
    let since = Instant::now();
    if set_tdp(t, &w, 30).await {
        let ((m1, m2), (s1, s2)) = w.kernel.pl();
        t.ok(
            m1 == 30.0 && s1 == 30.0,
            format!("after TdpLimit 30: PL1 {m1}/{s1} W"),
        );
        t.ok(
            m2 >= 30.0 && s2 >= 30.0,
            format!("after TdpLimit 30 above PL2 20: PL2 {m2}/{s2} W must be at least PL1"),
        );
        let saw = w
            .eventually(Duration::from_secs(2), || async {
                w.saw("boost", "raised-with-sustained", since)
                    || w.saw("tdp", "raised-with-sustained", since)
            })
            .await;
        t.ok(
            saw,
            "no Changed(..., \"raised-with-sustained\") after PL1 rose above PL2",
        );
    }
    // Lowering.
    if set_tdp(t, &w, 10).await {
        let ((m1, m2), (s1, s2)) = w.kernel.pl();
        t.ok(
            m1 == 10.0 && s1 == 10.0,
            format!("after TdpLimit 10: PL1 {m1}/{s1} W"),
        );
        t.ok(m2 >= 10.0 && s2 >= 10.0, "PL2 below PL1 after lowering");
    }
    for bad in [4u32, 36, 0, u32::MAX] {
        let r = w
            .relay
            .set_remote("TdpLimit1", "TdpLimit", Value::U32(bad))
            .await;
        t.err(&r, "InvalidArgs", None, &format!("TdpLimit = {bad}"));
    }
    t.violations(&w);
}

async fn boost_state(w: &World) -> (Option<String>, Option<u32>, Option<u32>) {
    (
        w.hostd.prop_as("PowerLimits1", "BoostMode").await,
        w.hostd.prop_as("PowerLimits1", "BoostLimit").await,
        w.hostd.prop_as("PowerLimits1", "EffectiveBoostLimit").await,
    )
}

async fn set_boost(t: &mut T, w: &World, mode: &str, limit: u32, offset: u32) -> Option<u32> {
    match w
        .hostd
        .hw1("PowerLimits1", "SetBoost", &(mode, limit, offset))
        .await
    {
        Ok(m) => m.body().deserialize::<u32>().ok(),
        Err(e) => {
            t.fail(format!("SetBoost({mode}, {limit}, {offset}): {e:?}"));
            None
        }
    }
}

async fn boost_modes(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let modes: Option<Vec<String>> = w.hostd.prop_as("PowerLimits1", "AvailableBoostModes").await;
    t.ok(
        modes.as_deref() == Some(&["firmware".to_string(), "follow".into(), "manual".into()][..]),
        format!("AvailableBoostModes {modes:?}"),
    );
    let lmax: Option<u32> = w.hostd.prop_as("PowerLimits1", "BoostLimitMax").await;
    t.ok(
        lmax == Some(52),
        format!("BoostLimitMax {lmax:?}, expected 52 W"),
    );
    set_tdp(t, &w, 25).await;
    let eff = set_boost(t, &w, "manual", 40, 0).await;
    t.ok(
        eff == Some(40),
        format!("SetBoost manual 40 returned {eff:?}"),
    );
    let ((_, m2), (_, s2)) = w.kernel.pl();
    t.ok(
        m2 == 40.0 && s2 == 40.0,
        format!("manual 40: PL2 {m2}/{s2} W"),
    );
    t.ok(
        boost_state(&w).await == (Some("manual".into()), Some(40), Some(40)),
        format!("properties after manual 40: {:?}", boost_state(&w).await),
    );
    let d = w.hostd.describe("boost").await.unwrap_or_default();
    t.ok(
        d_str(&d, "lease").as_deref() == Some(w.hostd.name().as_str()),
        format!(
            "boost lease is {:?}, expected the caller {}",
            d_str(&d, "lease"),
            w.hostd.name()
        ),
    );
    // manual below PL1: PL2 = max(limit, PL1).
    let eff = set_boost(t, &w, "manual", 10, 0).await;
    t.ok(
        eff == Some(25),
        format!("manual 10 with PL1 25 returned {eff:?}, expected 25 (PL2 = max(limit, PL1))"),
    );
    // follow.
    let eff = set_boost(t, &w, "follow", 0, 10).await;
    t.ok(
        eff == Some(35),
        format!("follow +10 with PL1 25 returned {eff:?}, expected 35"),
    );
    set_tdp(t, &w, 30).await;
    let ok = w
        .eventually(Duration::from_secs(3), || async {
            w.kernel.pl().0 .1 == 40.0 && w.kernel.pl().1 .1 == 40.0
        })
        .await;
    t.ok(
        ok,
        format!(
            "follow +10: Steam set PL1 30 but PL2 is {:?}, expected 40 (recomputed)",
            w.kernel.pl()
        ),
    );
    set_tdp(t, &w, 35).await;
    let eff = set_boost(t, &w, "follow", 0, 20).await;
    t.ok(
        eff == Some(52),
        format!("follow +20 with PL1 35 returned {eff:?}, expected min(55, 52) = 52"),
    );
    // firmware ends the lease and restores the compiled default.
    let eff = set_boost(t, &w, "firmware", 0, 0).await;
    t.ok(
        eff == Some(52),
        format!("firmware returned {eff:?}, expected 52"),
    );
    let d = w.hostd.describe("boost").await.unwrap_or_default();
    t.ok(
        d_str(&d, "lease").as_deref() == Some(""),
        format!(
            "lease after firmware is {:?}, expected \"\"",
            d_str(&d, "lease")
        ),
    );
    t.violations(&w);
}

async fn readback(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let pl2 = "intel-rapl-mmio:0/constraint_1_power_limit_uw";
    w.kernel.ignore(pl2, true);
    let r = w
        .hostd
        .hw1("PowerLimits1", "SetBoost", &("manual", 40u32, 0u32))
        .await;
    t.err(
        &r,
        "NotApplied",
        Some("boost="),
        "SetBoost when the MMIO PL2 write does not take",
    );
    w.kernel.ignore(pl2, false);
    if w.kernel.mode() == Mode::Kernel {
        w.kernel.skew(pl2, 200_000);
        let r = w
            .hostd
            .hw1("PowerLimits1", "SetBoost", &("manual", 41u32, 0u32))
            .await;
        t.yes(
            &r,
            "SetBoost manual 41 landing 200 mW low (inside the 250 mW tolerance)",
        );
        w.kernel.skew(pl2, 300_000);
        let r = w
            .hostd
            .hw1("PowerLimits1", "SetBoost", &("manual", 42u32, 0u32))
            .await;
        t.err(
            &r,
            "NotApplied",
            Some("boost="),
            "SetBoost manual 42 landing 300 mW low",
        );
        w.kernel.skew(pl2, 0);
    } else {
        t.note("tolerance cases need the suite's kernel model (--kernel suite); not run");
    }
    let remote = "intel-rapl-mmio:0/constraint_0_power_limit_uw";
    w.kernel.ignore(remote, true);
    let r = w
        .relay
        .set_remote("TdpLimit1", "TdpLimit", Value::U32(20))
        .await;
    t.ok(
        r.is_err(),
        "TdpLimit set succeeded although the MMIO PL1 write did not take",
    );
    w.kernel.ignore(remote, false);
    t.violations(&w);
}

async fn locked(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    w.kernel
        .fail("intel-rapl:0/constraint_1_power_limit_uw", libc::EACCES, 0);
    let r = w
        .hostd
        .hw1("PowerLimits1", "SetBoost", &("manual", 40u32, 0u32))
        .await;
    t.err(
        &r,
        "Locked",
        None,
        "SetBoost while the MSR PL2 constraint is locked",
    );
    let d = w.hostd.describe("boost").await.unwrap_or_default();
    t.ok(d_bool(&d, "available") == Some(false) && d_str(&d, "reason").as_deref() == Some("locked"), format!("after Locked, Describe(boost) is available {:?} reason {:?}, expected false/\"locked\"", d_bool(&d, "available"), d_str(&d, "reason")));
    let knobs: Option<Vec<String>> = w.hostd.prop_as("Provider1", "Knobs").await;
    t.ok(
        knobs
            .as_ref()
            .is_some_and(|k| !k.contains(&"boost".to_string())),
        format!("Knobs still lists boost after Locked: {knobs:?}"),
    );
    t.violations(&w);
}
