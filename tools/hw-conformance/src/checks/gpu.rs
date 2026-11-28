// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! GPU: the GpuPerformanceLevel1 and GpuPowerProfile1 remotes and GpuRange1 (SPEC §11.6,
//! hw1.xml GpuRange1): manual pins min = max, auto writes the range, EAGAIN retried.

use std::time::Duration;

use zbus::zvariant::Value;

use super::{check, Check, Ctx, T};
use crate::kernel::{path, RP0, RPN};
use crate::world::{World, WorldOpts};

pub fn checks() -> Vec<Check> {
    vec![
        check!("gpu.levels", "manual pins min = max = ManualGpuClock in [rpn, rp0]; auto restores the range (§11.6)", levels),
        check!("gpu.range", "SetAutoRange applies while auto, is held while manual, keeps min <= max (hw1.xml GpuRange1)", range),
        check!("gpu.eagain", "the kernel's EAGAIN is retried 3 times 0.3 s apart, then NotApplied (hw1.xml GpuRange1)", eagain),
        check!("gpu.power-profile", "GpuPowerProfile base/power_saving, read back (§11.6)", power_profile),
    ]
}

async fn level(t: &mut T, w: &World, l: &str) -> bool {
    let r = w
        .relay
        .set_remote(
            "GpuPerformanceLevel1",
            "GpuPerformanceLevel",
            Value::from(l),
        )
        .await;
    t.yes(&r, &format!("GpuPerformanceLevel = {l}"))
}

async fn levels(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    level(t, &w, "manual").await;
    let r = w
        .relay
        .set_remote("GpuPerformanceLevel1", "ManualGpuClock", Value::U32(1200))
        .await;
    t.yes(&r, "ManualGpuClock = 1200");
    let ok = w
        .eventually(Duration::from_secs(2), || async {
            w.kernel.gpu() == (1200, 1200)
        })
        .await;
    t.ok(
        ok,
        format!(
            "manual 1200 MHz: min/max are {:?}, expected 1200/1200",
            w.kernel.gpu()
        ),
    );
    let lv = w
        .relay
        .get_remote("GpuPerformanceLevel1", "GpuPerformanceLevel")
        .await
        .ok()
        .and_then(|v| String::try_from(v).ok());
    t.ok(
        lv.as_deref() == Some("manual"),
        format!("GpuPerformanceLevel reads {lv:?}"),
    );
    for bad in [RPN - 1, RP0 + 1, 0, u32::MAX] {
        let r = w
            .relay
            .set_remote("GpuPerformanceLevel1", "ManualGpuClock", Value::U32(bad))
            .await;
        t.err(&r, "InvalidArgs", None, &format!("ManualGpuClock = {bad}"));
    }
    let r = w
        .relay
        .set_remote(
            "GpuPerformanceLevel1",
            "GpuPerformanceLevel",
            Value::from("high"),
        )
        .await;
    t.err(&r, "InvalidArgs", None, "GpuPerformanceLevel = high");
    level(t, &w, "auto").await;
    let ok = w
        .eventually(Duration::from_secs(2), || async {
            w.kernel.gpu() == (RPN, RP0)
        })
        .await;
    t.ok(
        ok,
        format!(
            "back to auto: min/max {:?}, expected the boot range {RPN}/{RP0}",
            w.kernel.gpu()
        ),
    );
    t.ok(
        w.kernel
            .read(&format!("{}/min_freq", path::MEDIA_FREQ0))
            .as_deref()
            == Some("600"),
        "the media GT changed",
    );
    t.violations(&w);
}

async fn range(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let r = w
        .hostd
        .hw1("GpuRange1", "SetAutoRange", &(300u32, 1500u32))
        .await;
    t.yes(&r, "SetAutoRange(300, 1500) while auto");
    t.ok(
        w.kernel.gpu() == (300, 1500),
        format!(
            "auto range: min/max {:?}, expected 300/1500",
            w.kernel.gpu()
        ),
    );
    let p: (Option<u32>, Option<u32>) = (
        w.hostd.prop_as("GpuRange1", "AutoMinFreq").await,
        w.hostd.prop_as("GpuRange1", "AutoMaxFreq").await,
    );
    t.ok(
        p == (Some(300), Some(1500)),
        format!("AutoMinFreq/AutoMaxFreq {p:?}"),
    );
    let fb: (Option<u32>, Option<u32>) = (
        w.hostd.prop_as("GpuRange1", "FreqMin").await,
        w.hostd.prop_as("GpuRange1", "FreqMax").await,
    );
    t.ok(
        fb == (Some(RPN), Some(RP0)),
        format!("FreqMin/FreqMax {fb:?}, expected rpn/rp0"),
    );
    // A range entirely above, then below, the current one (order matters for min <= max).
    t.yes(
        &w.hostd
            .hw1("GpuRange1", "SetAutoRange", &(1600u32, 2000u32))
            .await,
        "SetAutoRange(1600, 2000)",
    );
    t.yes(
        &w.hostd
            .hw1("GpuRange1", "SetAutoRange", &(200u32, 400u32))
            .await,
        "SetAutoRange(200, 400)",
    );
    t.ok(
        w.kernel.gpu() == (200, 400),
        format!("min/max {:?}, expected 200/400", w.kernel.gpu()),
    );
    // Steam's manual wins; the range is held and applied on the way back.
    level(t, &w, "manual").await;
    let _ = w
        .relay
        .set_remote("GpuPerformanceLevel1", "ManualGpuClock", Value::U32(1200))
        .await;
    w.eventually(Duration::from_secs(2), || async {
        w.kernel.gpu() == (1200, 1200)
    })
    .await;
    t.yes(
        &w.hostd
            .hw1("GpuRange1", "SetAutoRange", &(400u32, 1600u32))
            .await,
        "SetAutoRange(400, 1600) while manual",
    );
    t.ok(
        w.kernel.gpu() == (1200, 1200),
        format!(
            "SetAutoRange while manual changed the pinned clock: {:?}",
            w.kernel.gpu()
        ),
    );
    level(t, &w, "auto").await;
    let ok = w
        .eventually(Duration::from_secs(2), || async {
            w.kernel.gpu() == (400, 1600)
        })
        .await;
    t.ok(
        ok,
        format!(
            "back to auto: {:?}, expected the held range 400/1600",
            w.kernel.gpu()
        ),
    );
    for (lo, hi) in [
        (1600u32, 1500u32),
        (RPN - 1, RP0),
        (RPN, RP0 + 1),
        (0, 0),
        (u32::MAX, u32::MAX),
    ] {
        let r = w.hostd.hw1("GpuRange1", "SetAutoRange", &(lo, hi)).await;
        t.err(
            &r,
            "InvalidArgs",
            None,
            &format!("SetAutoRange({lo}, {hi})"),
        );
    }
    t.violations(&w);
}

/// Per GT frequency file: the EAGAIN answers and their times (ms), from `writes`.
fn eagain_per_file(writes: &[crate::kernel::WriteRecord]) -> Vec<(String, Vec<u64>, bool)> {
    let mut out: Vec<(String, Vec<u64>, bool)> = Vec::new();
    for r in writes
        .iter()
        .filter(|r| r.path.starts_with(path::FREQ0) && r.path.ends_with("_freq"))
    {
        let i = match out.iter().position(|e| e.0 == r.path) {
            Some(i) => i,
            None => {
                out.push((r.path.clone(), Vec::new(), false));
                out.len() - 1
            }
        };
        if r.result == "EAGAIN" {
            out[i].1.push(r.at_ms);
        } else if r.result == "ok" {
            out[i].2 = true;
        }
    }
    out
}

async fn eagain(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let kernel_mode = w.kernel.mode() == crate::supervise::Mode::Kernel;
    // "retried 3 times 0.3 s apart": one try and three retries per file.
    let gap_ms = (w.secs(0.3).as_millis() as u64) * 8 / 10;
    let m = w.kernel.mark();
    w.kernel.fail("gt0/freq0/min_freq", libc::EAGAIN, 2);
    w.kernel.fail("gt0/freq0/max_freq", libc::EAGAIN, 2);
    let r = w
        .hostd
        .hw1("GpuRange1", "SetAutoRange", &(200u32, 2000u32))
        .await;
    t.yes(
        &r,
        "SetAutoRange with two EAGAINs per file (3 retries allowed)",
    );
    t.ok(
        w.kernel.gpu() == (200, 2000),
        format!("after the retries: {:?}", w.kernel.gpu()),
    );
    if kernel_mode {
        for (f, times, ok) in eagain_per_file(&w.kernel.provider_writes_since(m)) {
            t.ok(
                times.len() == 2 && ok,
                format!(
                    "{f}: {} EAGAIN answers then {}, expected 2 then a write that took",
                    times.len(),
                    if ok { "ok" } else { "no success" }
                ),
            );
        }
    }
    w.kernel.clear_faults();
    let m = w.kernel.mark();
    w.kernel.fail("gt0/freq0/min_freq", libc::EAGAIN, 0);
    w.kernel.fail("gt0/freq0/max_freq", libc::EAGAIN, 0);
    let r = w
        .hostd
        .hw1("GpuRange1", "SetAutoRange", &(300u32, 1900u32))
        .await;
    t.err(
        &r,
        "NotApplied",
        None,
        "SetAutoRange while the GT keeps answering EAGAIN",
    );
    if kernel_mode {
        let per = eagain_per_file(&w.kernel.provider_writes_since(m));
        t.ok(
            !per.is_empty(),
            "no write to min_freq or max_freq was tried",
        );
        for (f, times, _) in &per {
            t.ok(
                times.len() == 4,
                format!(
                    "{f}: {} tries, expected 4 (one and 3 retries) before NotApplied",
                    times.len()
                ),
            );
            let short = times
                .windows(2)
                .map(|p| p[1] - p[0])
                .filter(|d| *d < gap_ms)
                .count();
            t.ok(
                short == 0,
                format!("{f}: {short} retries less than 0.3 s after the previous try"),
            );
        }
        // The pair is applied in order (min <= max); a file whose write never took leaves the
        // other one where the kernel accepted it.
        let (lo, hi) = w.kernel.gpu();
        t.ok(
            lo <= hi,
            format!("min {lo} above max {hi} after the failed range"),
        );
    }
    w.kernel.clear_faults();
    t.violations(&w);
}

async fn power_profile(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let rel = format!("{}/power_profile", path::FREQ0);
    let av = w
        .relay
        .get_remote("GpuPowerProfile1", "AvailableGpuPowerProfiles")
        .await
        .ok()
        .and_then(|v| Vec::<String>::try_from(v).ok());
    t.ok(
        av.as_deref() == Some(&["base".to_string(), "power_saving".to_string()][..]),
        format!("AvailableGpuPowerProfiles {av:?}"),
    );
    let r = w
        .relay
        .set_remote(
            "GpuPowerProfile1",
            "GpuPowerProfile",
            Value::from("power_saving"),
        )
        .await;
    t.yes(&r, "GpuPowerProfile = power_saving");
    t.ok(
        w.kernel.bracketed(&rel) == "power_saving",
        format!("power_profile shows {:?}", w.kernel.read(&rel)),
    );
    let got = w
        .relay
        .get_remote("GpuPowerProfile1", "GpuPowerProfile")
        .await
        .ok()
        .and_then(|v| String::try_from(v).ok());
    t.ok(
        got.as_deref() == Some("power_saving"),
        format!("GpuPowerProfile reads {got:?}"),
    );
    w.kernel.fail("gt0/freq0/power_profile", libc::EAGAIN, 2);
    let r = w
        .relay
        .set_remote("GpuPowerProfile1", "GpuPowerProfile", Value::from("base"))
        .await;
    t.yes(&r, "GpuPowerProfile = base with two EAGAINs");
    t.ok(
        w.kernel.bracketed(&rel) == "base",
        format!("power_profile shows {:?}", w.kernel.read(&rel)),
    );
    w.kernel.clear_faults();
    let r = w
        .relay
        .set_remote("GpuPowerProfile1", "GpuPowerProfile", Value::from("turbo"))
        .await;
    t.err(&r, "InvalidArgs", None, "GpuPowerProfile = turbo");
    t.violations(&w);
}
