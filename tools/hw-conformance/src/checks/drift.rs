// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! Held values: re-assert after AC changes and resume, stop after two mismatches outside
//! the grace windows, never fight a lower value (SPEC §11.7, hw1.xml TdpLimit1).

use std::time::{Duration, Instant};

use zbus::zvariant::Value;

use super::{check, Check, Ctx, T};
use crate::kernel::path;
use crate::world::{d_bool, WorldOpts};

pub fn checks() -> Vec<Check> {
    vec![
        check!("drift.reassert-ac", "after an AC change rewrites the MMIO limits, the held PL1 and PL2 come back (2 s debounce, 20 s grace; reasserted-ac)", reassert_ac),
        check!("drift.reassert-resume", "after resume the held limits come back (+3 s, verified at +10 s; reasserted-resume)", reassert_resume),
        check!("drift.overridden", "a lower PL1 from another writer is never fought; two mismatches mark it overridden until TakeControl", overridden),
    ]
}

async fn reassert_ac(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    t.yes(
        &w.relay
            .set_remote("TdpLimit1", "TdpLimit", Value::U32(25))
            .await,
        "TdpLimit 25",
    );
    t.yes(
        &w.hostd
            .hw1("PowerLimits1", "SetBoost", &("manual", 45u32, 0u32))
            .await,
        "SetBoost manual 45",
    );
    let since = Instant::now();
    w.kernel.set_ac(true); // firmware: MMIO back to 35/52 W
    let ok = w
        .eventually(w.secs(10.0) + Duration::from_secs(3), || async {
            w.kernel.pl().0 == (25.0, 45.0)
        })
        .await;
    t.ok(
        ok,
        format!(
            "after plugging in, MMIO PL1/PL2 are {:?}, expected the held 25/45 W",
            w.kernel.pl().0
        ),
    );
    let saw = w
        .eventually(Duration::from_secs(2), || async {
            w.saw("tdp", "reasserted-ac", since) || w.saw("boost", "reasserted-ac", since)
        })
        .await;
    t.ok(saw, "no Changed(..., reasserted-ac)");
    let d = w.hostd.describe("tdp").await.unwrap_or_default();
    t.ok(
        d_bool(&d, "overridden") == Some(false),
        "the firmware's AC rewrite marked tdp overridden",
    );
    t.violations(&w);
}

async fn reassert_resume(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    t.yes(
        &w.relay
            .set_remote("TdpLimit1", "TdpLimit", Value::U32(20))
            .await,
        "TdpLimit 20",
    );
    w.logind.prepare_for_sleep(true).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    w.kernel.resume_firmware(); // MSR back to 25/52 W
    let since = Instant::now();
    w.logind.prepare_for_sleep(false).await;
    let ok = w
        .eventually(w.secs(12.0) + Duration::from_secs(3), || async {
            w.kernel.pl().1 .0 == 20.0
        })
        .await;
    t.ok(
        ok,
        format!(
            "after resume, MSR PL1 is {}, expected the held 20 W",
            w.kernel.pl().1 .0
        ),
    );
    let saw = w
        .eventually(Duration::from_secs(2), || async {
            w.saw("tdp", "reasserted-resume", since)
        })
        .await;
    t.ok(saw, "no Changed(tdp, reasserted-resume)");
    t.violations(&w);
}

async fn overridden(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    t.yes(
        &w.relay
            .set_remote("TdpLimit1", "TdpLimit", Value::U32(25))
            .await,
        "TdpLimit 25",
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    let since = Instant::now();
    let mark = w.kernel.mark();
    // thermald lowers PL1 on both zones.
    w.kernel.set_rapl("intel-rapl-mmio:0", 0, 20.0);
    w.kernel.set_rapl("intel-rapl:0", 0, 20.0);
    let saw = w
        .eventually(w.secs(20.0) + Duration::from_secs(5), || async {
            w.saw("tdp", "overridden", since)
        })
        .await;
    t.ok(
        saw,
        "no Changed(tdp, overridden) within 25 s of another writer lowering PL1",
    );
    let d = w.hostd.describe("tdp").await.unwrap_or_default();
    t.ok(
        d_bool(&d, "overridden") == Some(true),
        "Describe(tdp).overridden is not true",
    );
    let fought: Vec<_> = w
        .kernel
        .provider_writes_since(mark)
        .into_iter()
        .filter(|r| r.path.ends_with("constraint_0_power_limit_uw"))
        .collect();
    t.ok(
        fought.is_empty(),
        format!("the provider rewrote PL1 after another writer lowered it: {fought:?}"),
    );
    t.ok(
        w.kernel.pl().0 .0 == 20.0 && w.kernel.pl().1 .0 == 20.0,
        "the lowered PL1 did not stay",
    );
    // TakeControl clears it and writes the held value once.
    let mark = w.kernel.mark();
    t.yes(
        &w.hostd
            .hw1("Provider1", "TakeControl", &(vec!["tdp"],))
            .await,
        "TakeControl([tdp])",
    );
    let back = w
        .eventually(Duration::from_secs(3), || async {
            w.kernel.pl().0 .0 == 25.0 && w.kernel.pl().1 .0 == 25.0
        })
        .await;
    t.ok(
        back,
        format!(
            "after TakeControl PL1 is {:?}, expected 25 W again",
            (w.kernel.pl().0 .0, w.kernel.pl().1 .0)
        ),
    );
    let d = w.hostd.describe("tdp").await.unwrap_or_default();
    t.ok(
        d_bool(&d, "overridden") == Some(false),
        "overridden still true after TakeControl",
    );
    let pl1_writes = w
        .kernel
        .provider_writes_since(mark)
        .into_iter()
        .filter(|r| r.path == path::limit("intel-rapl:0", 0))
        .count();
    t.ok(
        pl1_writes == 1,
        format!("TakeControl wrote the MSR PL1 {pl1_writes} times, expected once"),
    );
    t.violations(&w);
}
