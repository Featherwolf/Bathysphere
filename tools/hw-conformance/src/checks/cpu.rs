// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! CPU: EPP per core type and its co-writers, CPU caps and the AC-only floor, the SoC
//! slider (hw1.xml CpuEnergy1, CpuLimits1, SocBalance1; SPEC §11.7).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use zbus::zvariant::Value;

use super::{check, Check, Ctx, T};
use crate::kernel::{path, POLICIES};
use crate::world::{d_bool, d_str, World, WorldOpts};

pub fn checks() -> Vec<Check> {
    vec![
        check!("epp.cowriters", "EPP is Busy and unavailable while power-profiles-daemon or tuned-ppd owns PowerProfiles (§11.7)", epp_cowriters),
        check!("epp.set", "SetEnergyPreference all or per core type, validated; Busy \"governor\" under performance (hw1.xml CpuEnergy1)", epp_set),
        check!("cpu.limits", "caps, the AC-only floor capped on unplug, per-type maximum with no_turbo read-back (hw1.xml CpuLimits1)", cpu_limits),
        check!("soc.balance", "offset, balance (hex), then balanced only when the profile reads balanced; Active (hw1.xml SocBalance1)", soc),
    ]
}

fn epp_of(w: &World, i: usize) -> String {
    w.kernel
        .read(&format!(
            "{}/policy{i}/energy_performance_preference",
            path::CPUFREQ
        ))
        .unwrap_or_default()
}

async fn epp_cowriters(ctx: &Ctx, t: &mut T) {
    for (tuned, name) in [(false, "power-profiles-daemon"), (true, "tuned-ppd")] {
        let opts = WorldOpts {
            ppd: Some(tuned),
            ..Default::default()
        };
        let Some(w) = ctx.world(t, opts).await else {
            return;
        };
        let mark = w.kernel.mark();
        let d = w.hostd.describe("epp").await.unwrap_or_default();
        t.ok(
            d_bool(&d, "available") == Some(false),
            format!("epp available while {name} runs"),
        );
        t.ok(
            d_str(&d, "reason").as_deref() == Some(&format!("busy:{name}")[..]),
            format!(
                "epp reason {:?}, expected \"busy:{name}\"",
                d_str(&d, "reason")
            ),
        );
        let knobs: Option<Vec<String>> = w.hostd.prop_as("Provider1", "Knobs").await;
        t.ok(
            knobs
                .as_ref()
                .is_some_and(|k| !k.contains(&"epp".to_string())),
            format!("Knobs lists epp while {name} runs: {knobs:?}"),
        );
        let m: HashMap<&str, &str> = [("all", "power")].into();
        let r = w
            .hostd
            .hw1("CpuEnergy1", "SetEnergyPreference", &(m,))
            .await;
        t.err(
            &r,
            "Busy",
            Some(name),
            &format!("SetEnergyPreference while {name} runs"),
        );
        t.ok(
            !w.kernel
                .provider_writes_since(mark)
                .iter()
                .any(|r| r.path.ends_with("energy_performance_preference")),
            format!("EPP written while {name} runs"),
        );
        t.violations(&w);
    }
}

async fn epp_set(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let types: Option<Vec<String>> = w.hostd.prop_as("CpuEnergy1", "CoreTypes").await;
    t.ok(
        types.as_deref() == Some(&["all".to_string(), "p".into(), "e".into(), "lpe".into()][..]),
        format!("CoreTypes {types:?}"),
    );
    let m: HashMap<&str, &str> = [("all", "power")].into();
    t.yes(
        &w.hostd
            .hw1("CpuEnergy1", "SetEnergyPreference", &(m,))
            .await,
        "SetEnergyPreference {all: power}",
    );
    t.ok(
        (0..POLICIES.len()).all(|i| epp_of(&w, i) == "power"),
        "not every policy reads power after {all: power}",
    );
    let m: HashMap<&str, &str> = [("p", "performance"), ("e", "balance_power")].into();
    t.yes(
        &w.hostd
            .hw1("CpuEnergy1", "SetEnergyPreference", &(m,))
            .await,
        "SetEnergyPreference {p, e}",
    );
    for (i, (kind, _, _)) in POLICIES.iter().enumerate() {
        let want = match *kind {
            "p" => "performance",
            "e" => "balance_power",
            _ => "power",
        };
        t.ok(
            epp_of(&w, i) == want,
            format!(
                "policy{i} ({kind}) reads {:?}, expected {want}",
                epp_of(&w, i)
            ),
        );
    }
    let shown: Option<HashMap<String, String>> =
        w.hostd.prop_as("CpuEnergy1", "EnergyPreference").await;
    t.ok(
        shown.as_ref().is_some_and(|s| {
            s.get("p").map(String::as_str) == Some("performance")
                && s.get("lpe").map(String::as_str) == Some("power")
                && !s.contains_key("all")
        }),
        format!("EnergyPreference {shown:?}"),
    );
    let mark = w.kernel.mark();
    for (what, m) in [
        ("{}", HashMap::new()),
        (
            "{all, p}",
            HashMap::from([("all", "power"), ("p", "power")]),
        ),
        ("{x}", HashMap::from([("x", "power")])),
        ("{p: fast}", HashMap::from([("p", "fast")])),
    ] {
        let r = w
            .hostd
            .hw1("CpuEnergy1", "SetEnergyPreference", &(m,))
            .await;
        t.err(
            &r,
            "InvalidArgs",
            None,
            &format!("SetEnergyPreference {what}"),
        );
    }
    t.ok(
        w.kernel.provider_writes_since(mark).is_empty(),
        "an invalid SetEnergyPreference wrote EPP",
    );
    for i in 0..POLICIES.len() {
        w.kernel.external(
            &format!("{}/policy{i}/scaling_governor", path::CPUFREQ),
            "performance",
        );
    }
    let m: HashMap<&str, &str> = [("all", "balance_power")].into();
    let r = w
        .hostd
        .hw1("CpuEnergy1", "SetEnergyPreference", &(m,))
        .await;
    t.err(
        &r,
        "Busy",
        Some("governor"),
        "SetEnergyPreference under the performance governor",
    );
    t.violations(&w);
}

fn pct(w: &World, which: &str) -> String {
    w.kernel
        .read(&format!("{}/{which}_perf_pct", path::PSTATE))
        .unwrap_or_default()
}

async fn limits(
    t: &mut T,
    w: &World,
    m: HashMap<&str, Value<'_>>,
    what: &str,
) -> Result<(), (String, String)> {
    let r = w
        .hostd
        .hw1("CpuLimits1", "SetCpuLimits", &(m,))
        .await
        .map(|_| ());
    if r.is_err() && !what.is_empty() {
        t.yes(&r, what);
    }
    r
}

async fn cpu_limits(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let mn: Option<u32> = w.hostd.prop_as("CpuLimits1", "MaxPerfPctMin").await;
    t.ok(mn == Some(30), format!("MaxPerfPctMin {mn:?}, expected 30"));
    let _ = limits(
        t,
        &w,
        [("max_perf_pct", Value::U32(60))].into(),
        "SetCpuLimits max 60",
    )
    .await;
    t.ok(
        pct(&w, "max") == "60",
        format!("max_perf_pct reads {}", pct(&w, "max")),
    );
    let mark = w.kernel.mark();
    let bad: Vec<(&str, HashMap<&str, Value<'_>>)> = vec![
        ("max 29", [("max_perf_pct", Value::U32(29))].into()),
        ("max 101", [("max_perf_pct", Value::U32(101))].into()),
        ("min 51", [("min_perf_pct", Value::U32(51))].into()),
        (
            "min above max",
            [
                ("max_perf_pct", Value::U32(40)),
                ("min_perf_pct", Value::U32(45)),
            ]
            .into(),
        ),
        ("unknown key", [("turbo", Value::U32(1))].into()),
        ("wrong type", [("max_perf_pct", Value::from("60"))].into()),
        ("empty", HashMap::new()),
        (
            "unknown core type",
            [(
                "core_type_max_freq",
                Value::from(HashMap::from([("x".to_string(), 3000u32)])),
            )]
            .into(),
        ),
        (
            "frequency above cpuinfo_max",
            [(
                "core_type_max_freq",
                Value::from(HashMap::from([("p".to_string(), 6000u32)])),
            )]
            .into(),
        ),
        (
            "core type all",
            [(
                "core_type_max_freq",
                Value::from(HashMap::from([("all".to_string(), 3000u32)])),
            )]
            .into(),
        ),
    ];
    for (what, m) in bad {
        let r = w.hostd.hw1("CpuLimits1", "SetCpuLimits", &(m,)).await;
        t.err(&r, "InvalidArgs", None, &format!("SetCpuLimits {what}"));
    }
    let writes = w.kernel.provider_writes_since(mark);
    t.ok(
        writes.is_empty(),
        format!("an invalid SetCpuLimits wrote sysfs: {writes:?}"),
    );
    let r = limits(t, &w, [("min_perf_pct", Value::U32(40))].into(), "").await;
    t.err(
        &r,
        "Busy",
        Some("battery"),
        "a raised min_perf_pct on battery",
    );
    w.kernel.set_ac(true);
    let ac_ok = w
        .eventually(w.secs(8.0) + Duration::from_secs(2), || async {
            w.hostd
                .hw1(
                    "CpuLimits1",
                    "SetCpuLimits",
                    &(HashMap::from([("min_perf_pct", Value::U32(40))]),),
                )
                .await
                .is_ok()
        })
        .await;
    t.ok(
        ac_ok,
        "a raised min_perf_pct was still refused 10 s after AC was plugged",
    );
    t.ok(
        pct(&w, "min") == "40",
        format!("min_perf_pct reads {} on AC", pct(&w, "min")),
    );
    let since = Instant::now();
    w.kernel.set_ac(false);
    let back = w
        .eventually(w.secs(10.0) + Duration::from_secs(2), || async {
            pct(&w, "min") == "9"
        })
        .await;
    t.ok(
        back,
        format!(
            "min_perf_pct still {} after unplugging (expected the snapshot 9)",
            pct(&w, "min")
        ),
    );
    let saw = w
        .eventually(Duration::from_secs(2), || async {
            w.saw("cpuLimits", "capped-battery", since)
        })
        .await;
    t.ok(saw, "no Changed(cpuLimits, capped-battery) on unplug");
    // Per-type maximum.
    let core: HashMap<String, u32> = [("p".to_string(), 3000)].into();
    let _ = limits(
        t,
        &w,
        [("core_type_max_freq", Value::from(core))].into(),
        "core_type_max_freq {p: 3000}",
    )
    .await;
    for (i, (kind, max, _)) in POLICIES.iter().enumerate() {
        let got = w
            .kernel
            .read(&format!("{}/policy{i}/scaling_max_freq", path::CPUFREQ))
            .unwrap_or_default();
        let want = if *kind == "p" {
            "3000000".to_string()
        } else {
            max.to_string()
        };
        t.ok(
            got == want,
            format!("policy{i} scaling_max_freq {got}, expected {want}"),
        );
    }
    w.kernel
        .external(&format!("{}/no_turbo", path::PSTATE), "1");
    let core: HashMap<String, u32> = [("e".to_string(), 3500)].into();
    let _ = limits(
        t,
        &w,
        [("core_type_max_freq", Value::from(core))].into(),
        "core_type_max_freq {e: 3500} with no_turbo 1 (read back as min(value, base_frequency))",
    )
    .await;
    w.kernel
        .external(&format!("{}/no_turbo", path::PSTATE), "0");
    t.violations(&w);
}

async fn soc(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let bal = format!("{}/slider_balance", path::SOC);
    let off = format!("{}/slider_offset", path::SOC);
    let prof = format!("{}/profile", path::PROFILE);
    let mark = w.kernel.mark();
    t.yes(
        &w.hostd
            .hw1("SocBalance1", "SetSocBalance", &(4u32, 1u32))
            .await,
        "SetSocBalance(4, 1)",
    );
    t.ok(
        w.kernel.read(&bal).as_deref() == Some("04")
            && w.kernel.read(&off).as_deref() == Some("01"),
        format!(
            "slider {:?}/{:?}, expected 04/01",
            w.kernel.read(&bal),
            w.kernel.read(&off)
        ),
    );
    let writes = w.kernel.provider_writes_since(mark);
    let order: Vec<&str> = writes
        .iter()
        .filter(|r| r.result == "ok")
        .map(|r| r.path.rsplit('/').next().unwrap_or(""))
        .collect();
    if w.kernel.mode() == crate::supervise::Mode::Kernel {
        t.ok(
            order == ["slider_offset", "slider_balance", "profile"],
            format!("write order {order:?}, expected offset, balance, profile"),
        );
    }
    t.ok(
        writes
            .iter()
            .any(|r| r.path == prof && r.data == "balanced"),
        "the profile was not re-written as balanced",
    );
    let active: Option<bool> = w.hostd.prop_as("SocBalance1", "Active").await;
    t.ok(
        active == Some(true),
        format!("Active {active:?} while balanced"),
    );
    // Another owner (power-profiles-daemon) picks performance: values are held, not forced.
    w.kernel.external(&prof, "performance");
    let mark = w.kernel.mark();
    t.yes(
        &w.hostd
            .hw1("SocBalance1", "SetSocBalance", &(2u32, 0u32))
            .await,
        "SetSocBalance(2, 0) while performance",
    );
    t.ok(
        !w.kernel
            .provider_writes_since(mark)
            .iter()
            .any(|r| r.path == prof),
        "the provider wrote the platform profile while it read performance",
    );
    let inactive = w
        .eventually(Duration::from_secs(3), || async {
            w.hostd.prop_as::<bool>("SocBalance1", "Active").await == Some(false)
        })
        .await;
    t.ok(
        inactive,
        "Active is not false while the profile reads performance",
    );
    let held: (Option<u32>, Option<u32>) = (
        w.hostd.prop_as("SocBalance1", "Balance").await,
        w.hostd.prop_as("SocBalance1", "Offset").await,
    );
    t.ok(
        held == (Some(2), Some(0)),
        format!("Balance/Offset {held:?}, expected the held 2/0"),
    );
    w.kernel.external(&prof, "balanced");
    let active = w
        .eventually(w.secs(4.0) + Duration::from_secs(2), || async {
            w.hostd.prop_as::<bool>("SocBalance1", "Active").await == Some(true)
        })
        .await;
    t.ok(
        active,
        "Active did not become true after the profile returned to balanced",
    );
    t.ok(
        w.kernel.read(&bal).as_deref() == Some("02"),
        format!(
            "slider_balance {:?} after balanced, expected the held 02",
            w.kernel.read(&bal)
        ),
    );
    for (b, o) in [(0u32, 0u32), (6, 0), (3, 4), (u32::MAX, 0)] {
        let r = w.hostd.hw1("SocBalance1", "SetSocBalance", &(b, o)).await;
        t.err(&r, "InvalidArgs", None, &format!("SetSocBalance({b}, {o})"));
    }
    t.violations(&w);
}
