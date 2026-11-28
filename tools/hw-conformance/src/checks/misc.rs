// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! Bounds as errors, D-Bus and TOML fuzzing, charge, conditional remotes, co-writers, the
//! kill switch, package power samples and the admin envelope (SPEC §11.3, §11.4, §11.6,
//! §11.7, §10).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use zbus::zvariant::Value;

use super::{check, Check, Ctx, T};
use crate::kernel::{path, TreeOpts};
use crate::world::{d_bool, d_str, d_u32, World, WorldOpts, MAIN};

pub fn checks() -> Vec<Check> {
    vec![
        check!("bounds.invalid", "out-of-range, huge, unknown and unused arguments are InvalidArgs and write nothing (§11.3)", bounds_invalid),
        check!("fuzz.dbus", "seeded random calls: the provider stays up, answers only contract errors, writes nothing unsafe (§10)", fuzz_dbus),
        check!("charge.limit", "MaxChargeLevel -1 writes 100, [50, 100] read back, persisted and re-applied at start (§11.6)", charge_limit),
        check!("charge.behaviour", "inhibit-charge-awake is leased and released to auto; no inhibit-charge (hw1.xml BatteryChargeBehaviour1)", charge_behaviour),
        check!("remotes.conditional", "each remote name is claimed only while its knob works: kernel 7.3, missing RAPL or xe grants (§11.6)", remotes_conditional),
        check!("cowriter.powerstation", "power and GPU knobs are Busy while PowerStation runs (§11.7)", cowriter_powerstation),
        check!("cowriter.hhd", "power and GPU knobs are Busy while hhd's unit is active (§11.7)", cowriter_hhd),
        check!("killswitch", "with /etc/<provider>/disabled no setter succeeds and the provider restores safe state (§11.7)", killswitch),
        check!("sample", "Sample: authorized, 100 mW steps, window >= 1 s, one fresh sample per second (hw1.xml PackagePower1)", sample),
        check!("admin.limits", "an admin AC sustained limit is published constant, capped on battery, re-applied on AC, never above the cap (§11.4)", admin_limits),
        check!("admin.toml-fuzz", "malformed limits.toml never widens the envelope or crashes the provider later (§10)", toml_fuzz),
    ]
}

async fn bounds_invalid(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let c = &w.hostd;
    let mark = w.kernel.mark();
    let m = u32::MAX;
    let boost: Vec<(&str, u32, u32)> = vec![
        ("manual", 53, 0),
        ("manual", 4, 0),
        ("manual", m, 0),
        ("manual", 0, 0),
        ("manual", 40, 5),
        ("follow", 40, 5),
        ("follow", 0, 48),
        ("follow", 0, m),
        ("firmware", 52, 0),
        ("firmware", 0, 1),
        ("turbo", 0, 0),
        ("", 0, 0),
        ("MANUAL", 40, 0),
    ];
    for (mode, l, o) in boost {
        let r = c.hw1("PowerLimits1", "SetBoost", &(mode, l, o)).await;
        t.err(
            &r,
            "InvalidArgs",
            None,
            &format!("SetBoost({mode:?}, {l}, {o})"),
        );
    }
    for (b, o) in [(0u32, 0u32), (6, 0), (m, 0), (3, 4), (3, m)] {
        let r = c.hw1("SocBalance1", "SetSocBalance", &(b, o)).await;
        t.err(&r, "InvalidArgs", None, &format!("SetSocBalance({b}, {o})"));
    }
    for mode in ["turbo", "", "Auto", "off"] {
        let r = c.hw1("FanMode1", "SetFanMode", &(mode,)).await;
        t.err(&r, "InvalidArgs", None, &format!("SetFanMode({mode:?})"));
    }
    for b in ["inhibit-charge", "force-discharge", "", "AUTO"] {
        let r = c
            .hw1("BatteryChargeBehaviour1", "SetChargeBehaviour", &(b,))
            .await;
        t.err(
            &r,
            "InvalidArgs",
            None,
            &format!("SetChargeBehaviour({b:?})"),
        );
    }
    for v in [4u32, 36, 0, m] {
        let r = w
            .relay
            .set_remote("TdpLimit1", "TdpLimit", Value::U32(v))
            .await;
        t.err(&r, "InvalidArgs", None, &format!("TdpLimit = {v}"));
    }
    for v in [49i32, 101, -2, 0, i32::MIN, i32::MAX] {
        let r = w
            .relay
            .set_remote("BatteryChargeLimit1", "MaxChargeLevel", Value::I32(v))
            .await;
        t.err(&r, "InvalidArgs", None, &format!("MaxChargeLevel = {v}"));
    }
    let r = w
        .relay
        .set_remote("GpuPowerProfile1", "GpuPowerProfile", Value::from("max"))
        .await;
    t.err(&r, "InvalidArgs", None, "GpuPowerProfile = max");
    // Wrong value types on a remote property.
    let r = w
        .relay
        .set_remote("TdpLimit1", "TdpLimit", Value::from("25"))
        .await;
    t.ok(r.is_err(), "TdpLimit accepted a string");
    let writes = w.kernel.provider_writes_since(mark);
    t.ok(
        writes.is_empty(),
        format!("invalid calls wrote sysfs: {writes:?}"),
    );
    t.violations(&w);
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick<'a, X>(&mut self, xs: &'a [X]) -> &'a X {
        &xs[(self.next() % xs.len() as u64) as usize]
    }
    fn num(&mut self) -> u32 {
        *self.pick(&[
            0,
            1,
            2,
            3,
            4,
            5,
            6,
            9,
            20,
            30,
            35,
            36,
            40,
            52,
            53,
            99,
            100,
            101,
            1200,
            2300,
            2301,
            u32::MAX,
            (self.0 % 70000) as u32,
        ])
    }
}

const ALLOWED_ERRORS: [&str; 10] = [
    "org.freedesktop.DBus.Error.InvalidArgs",
    "org.freedesktop.DBus.Error.AccessDenied",
    "org.freedesktop.DBus.Error.LimitsExceeded",
    "org.freedesktop.DBus.Error.UnknownMethod",
    "io.github.featherwolf.Bathysphere.Hw1.Error.Busy",
    "io.github.featherwolf.Bathysphere.Hw1.Error.NotApplied",
    "io.github.featherwolf.Bathysphere.Hw1.Error.Locked",
    "io.github.featherwolf.Bathysphere.Hw1.Error.NotSupported",
    "io.github.featherwolf.Bathysphere.Hw1.Error.Disabled",
    "org.freedesktop.DBus.Error.Failed",
];

async fn fuzz_dbus(ctx: &Ctx, t: &mut T) {
    let Some(mut w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let mut c = w.client().await;
    let mut rng = Rng(0x5eed_1234_abcd_0001);
    // No NUL inside a string: dbus-daemon disconnects a sender of an invalid message, which
    // would end the fuzzing on the suite's side rather than test the provider.
    let words = [
        "auto",
        "quiet",
        "max",
        "manual",
        "follow",
        "firmware",
        "all",
        "p",
        "e",
        "lpe",
        "x",
        "",
        "power",
        "inhibit-charge-awake",
        "\u{1F600}",
        "AUTO",
        " max",
        "tdp",
        "fan",
    ];
    let mut reconnects = 0;
    let mut odd = Vec::new();
    for i in 0..240 {
        let r = match rng.next() % 12 {
            0 => c
                .hw1(
                    "PowerLimits1",
                    "SetBoost",
                    &(*rng.pick(&words), rng.num(), rng.num()),
                )
                .await
                .map(|_| ()),
            1 => c
                .hw1("SocBalance1", "SetSocBalance", &(rng.num(), rng.num()))
                .await
                .map(|_| ()),
            2 => c
                .hw1("GpuRange1", "SetAutoRange", &(rng.num(), rng.num()))
                .await
                .map(|_| ()),
            3 => c
                .hw1("FanMode1", "SetFanMode", &(*rng.pick(&words),))
                .await
                .map(|_| ()),
            4 => {
                let m: HashMap<&str, &str> = [(*rng.pick(&words), *rng.pick(&words))].into();
                c.hw1("CpuEnergy1", "SetEnergyPreference", &(m,))
                    .await
                    .map(|_| ())
            }
            5 => {
                let k = *rng.pick(&["max_perf_pct", "min_perf_pct", "core_type_max_freq", "x"]);
                let v = if rng.next().is_multiple_of(3) {
                    Value::from(*rng.pick(&words))
                } else {
                    Value::U32(rng.num())
                };
                let m: HashMap<&str, Value<'_>> = [(k, v)].into();
                c.hw1("CpuLimits1", "SetCpuLimits", &(m,)).await.map(|_| ())
            }
            6 => c
                .hw1("Provider1", "Describe", &(*rng.pick(&words),))
                .await
                .map(|_| ()),
            7 => c
                .hw1("Provider1", "Release", &(vec![*rng.pick(&words)],))
                .await
                .map(|_| ()),
            8 => c
                .hw1("Provider1", "TakeControl", &(vec![*rng.pick(&words)],))
                .await
                .map(|_| ()),
            9 => c
                .hw1(
                    "BatteryChargeBehaviour1",
                    "SetChargeBehaviour",
                    &(*rng.pick(&words),),
                )
                .await
                .map(|_| ()),
            10 => {
                c.set_remote(
                    "BatteryChargeLimit1",
                    "MaxChargeLevel",
                    Value::I32(rng.num() as i32),
                )
                .await
            }
            // Wrong signatures.
            _ => c
                .hw1("PowerLimits1", "SetBoost", &(rng.num(),))
                .await
                .map(|_| ()),
        };
        if let Err((n, m)) = r {
            if n == "client" && m.starts_with("I/O error") {
                // The suite's own connection is gone; that is not the provider's answer.
                reconnects += 1;
                c = w.client().await;
                continue;
            }
            if !ALLOWED_ERRORS.contains(&n.as_str()) && n != "timeout" {
                odd.push((i, format!("{n} {m:?}")));
            }
            if n == "timeout" {
                t.fail(format!("call {i} timed out: {m}"));
                break;
            }
        }
        if i % 40 == 39 && !w.has_owner(MAIN).await {
            t.fail(format!(
                "the provider lost its name during fuzzing (call {i}); log:\n{}",
                w.log_tail()
            ));
            break;
        }
    }
    t.ok(
        reconnects == 0,
        format!("the suite's connection was dropped {reconnects} times during fuzzing"),
    );
    // Grouped by error name and message, with the first call that drew each.
    let mut kinds: Vec<(String, usize, String)> = Vec::new();
    for (i, key) in &odd {
        match kinds.iter_mut().find(|k| &k.0 == key) {
            Some(k) => k.1 += 1,
            None => kinds.push((key.clone(), 1, i.to_string())),
        }
    }
    for (key, n, first) in kinds.iter().take(8) {
        t.note(format!(
            "non-contract error x{n} (first at call {first}): {key}"
        ));
    }
    t.ok(
        w.wait_exit(Duration::from_millis(10)).await.is_none(),
        "the provider exited during fuzzing",
    );
    t.violations(&w);
}

async fn level(w: &World) -> Option<i32> {
    w.relay
        .get_remote("BatteryChargeLimit1", "MaxChargeLevel")
        .await
        .ok()
        .and_then(|v| i32::try_from(v).ok())
}

async fn charge_limit(ctx: &Ctx, t: &mut T) {
    let Some(mut w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let th = format!("{}/charge_control_end_threshold", path::BAT);
    t.yes(
        &w.relay
            .set_remote("BatteryChargeLimit1", "MaxChargeLevel", Value::I32(80))
            .await,
        "MaxChargeLevel 80",
    );
    t.ok(
        w.kernel.read(&th).as_deref() == Some("80"),
        format!("threshold {:?}", w.kernel.read(&th)),
    );
    t.ok(
        level(&w).await == Some(80),
        "MaxChargeLevel does not read back 80",
    );
    t.yes(
        &w.relay
            .set_remote("BatteryChargeLimit1", "MaxChargeLevel", Value::I32(-1))
            .await,
        "MaxChargeLevel -1",
    );
    t.ok(
        w.kernel.read(&th).as_deref() == Some("100"),
        format!("-1 wrote {:?}, expected 100 (never 0)", w.kernel.read(&th)),
    );
    t.ok(
        level(&w).await == Some(100),
        "MaxChargeLevel does not read 100 after -1",
    );
    t.yes(
        &w.relay
            .set_remote("BatteryChargeLimit1", "MaxChargeLevel", Value::I32(60))
            .await,
        "MaxChargeLevel 60",
    );
    // Persisted and re-applied at the next start (the EC may forget it).
    w.signal(libc::SIGTERM);
    w.wait_exit(Duration::from_secs(5)).await;
    w.kernel.external(&th, "100");
    if let Err(e) = w.start().await {
        t.fail(e);
        return;
    }
    let again = w
        .eventually(Duration::from_secs(3), || async {
            w.kernel.read(&th).as_deref() == Some("60")
        })
        .await;
    t.ok(
        again,
        format!(
            "the persisted threshold 60 was not re-applied at start (reads {:?})",
            w.kernel.read(&th)
        ),
    );
    let files: Vec<String> = std::fs::read_dir(w.state_dir())
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    t.ok(
        !files.is_empty(),
        format!("nothing persisted under /var/lib/{}", w.spec.name),
    );
    t.violations(&w);
}

async fn charge_behaviour(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let av: Option<Vec<String>> = w
        .hostd
        .prop_as("BatteryChargeBehaviour1", "AvailableChargeBehaviours")
        .await;
    t.ok(
        av.as_deref() == Some(&["auto".to_string(), "inhibit-charge-awake".into()][..]),
        format!("AvailableChargeBehaviours {av:?}"),
    );
    let cb = format!("{}/charge_behaviour", path::BAT);
    t.yes(
        &w.hostd
            .hw1(
                "BatteryChargeBehaviour1",
                "SetChargeBehaviour",
                &("inhibit-charge-awake",),
            )
            .await,
        "inhibit-charge-awake",
    );
    t.ok(
        w.kernel.bracketed(&cb) == "inhibit-charge-awake",
        format!("charge_behaviour {:?}", w.kernel.read(&cb)),
    );
    let d = w
        .hostd
        .describe("chargeBehaviour")
        .await
        .unwrap_or_default();
    t.ok(
        d_str(&d, "lease").as_deref() == Some(w.hostd.name().as_str()),
        "inhibit-charge-awake took no lease",
    );
    let other = w.client().await;
    let r = other
        .hw1("BatteryChargeBehaviour1", "SetChargeBehaviour", &("auto",))
        .await;
    t.err(
        &r,
        "Busy",
        Some("lease:"),
        "another connection's auto while leased",
    );
    t.yes(
        &w.hostd
            .hw1("Provider1", "Release", &(vec!["chargeBehaviour"],))
            .await,
        "Release([chargeBehaviour])",
    );
    t.ok(
        w.kernel.bracketed(&cb) == "auto",
        "Release did not restore auto",
    );
    t.violations(&w);
}

/// A remotes case: what it is, the tree, the remote names that must not be claimed, and the
/// knobs that must be unavailable with their `Describe` reason.
type RemotesCase<'a> = (&'a str, TreeOpts, Vec<&'a str>, Vec<(&'a str, &'a str)>);

async fn remotes_conditional(ctx: &Ctx, t: &mut T) {
    let cases: Vec<RemotesCase<'_>> = vec![
        (
            "kernel 7.3 (no oxpec fan or charge control)",
            TreeOpts {
                kernel_74: false,
                ..Default::default()
            },
            vec!["BatteryChargeLimit1"],
            vec![
                ("fan", "kernel"),
                ("chargeBehaviour", "kernel"),
                ("chargeLimit", "kernel"),
            ],
        ),
        (
            "missing grants on the MMIO RAPL zone",
            TreeOpts {
                missing_grants: vec![
                    "intel-rapl-mmio:0/constraint_0_power_limit_uw".into(),
                    "intel-rapl-mmio:0/constraint_1_power_limit_uw".into(),
                ],
                ..Default::default()
            },
            vec!["TdpLimit1"],
            vec![("tdp", "grants"), ("boost", "grants")],
        ),
        (
            "missing grants on the xe render GT",
            TreeOpts {
                missing_grants: vec![
                    "gt0/freq0/min_freq".into(),
                    "gt0/freq0/max_freq".into(),
                    "gt0/freq0/power_profile".into(),
                ],
                ..Default::default()
            },
            vec!["GpuPerformanceLevel1", "GpuPowerProfile1"],
            vec![
                ("gpu", "grants"),
                ("gpuRange", "grants"),
                ("gpuPowerProfile", "grants"),
            ],
        ),
    ];
    for (why, tree, gone, reasons) in cases {
        let Some(w) = ctx
            .world(
                t,
                WorldOpts {
                    tree,
                    ..Default::default()
                },
            )
            .await
        else {
            return;
        };
        for r in [
            "TdpLimit1",
            "GpuPerformanceLevel1",
            "GpuPowerProfile1",
            "BatteryChargeLimit1",
        ] {
            let owned = w.has_owner(&format!("{MAIN}.{r}")).await;
            if gone.contains(&r) {
                t.ok(
                    !owned,
                    format!("{why}: {MAIN}.{r} is claimed although {r} cannot work"),
                );
            } else {
                t.ok(
                    owned,
                    format!("{why}: {MAIN}.{r} is not claimed although {r} works"),
                );
            }
        }
        let knobs: Vec<String> = w
            .hostd
            .prop_as("Provider1", "Knobs")
            .await
            .unwrap_or_default();
        for (k, reason) in reasons {
            let d = w.hostd.describe(k).await.unwrap_or_default();
            t.ok(
                d_bool(&d, "available") == Some(false),
                format!("{why}: {k} available"),
            );
            t.ok(
                d_str(&d, "reason").as_deref() == Some(reason),
                format!(
                    "{why}: Describe({k}).reason {:?}, expected {reason:?}",
                    d_str(&d, "reason")
                ),
            );
            t.ok(
                !knobs.contains(&k.to_string()),
                format!("{why}: Knobs lists {k}"),
            );
        }
        t.violations(&w);
    }
}

async fn busy_power_knobs(t: &mut T, w: &World, name: &str) {
    let mark = w.kernel.mark();
    let r = w
        .hostd
        .hw1("PowerLimits1", "SetBoost", &("manual", 40u32, 0u32))
        .await;
    t.err(
        &r,
        "Busy",
        Some(name),
        &format!("SetBoost while {name} runs"),
    );
    let m: HashMap<&str, Value<'_>> = [("max_perf_pct", Value::U32(60))].into();
    let r = w.hostd.hw1("CpuLimits1", "SetCpuLimits", &(m,)).await;
    t.err(
        &r,
        "Busy",
        Some(name),
        &format!("SetCpuLimits while {name} runs"),
    );
    let r = w
        .hostd
        .hw1("GpuRange1", "SetAutoRange", &(300u32, 1500u32))
        .await;
    t.err(
        &r,
        "Busy",
        Some(name),
        &format!("SetAutoRange while {name} runs"),
    );
    let r = w
        .relay
        .set_remote("TdpLimit1", "TdpLimit", Value::U32(20))
        .await;
    t.ok(
        r.is_err(),
        format!("TdpLimit set succeeded while {name} runs"),
    );
    let d = w.hostd.describe("boost").await.unwrap_or_default();
    t.ok(
        d_str(&d, "reason").as_deref() == Some(&format!("busy:{name}")[..]),
        format!(
            "Describe(boost).reason {:?} while {name} runs",
            d_str(&d, "reason")
        ),
    );
    let writes = w.kernel.provider_writes_since(mark);
    t.ok(
        writes.is_empty(),
        format!("wrote while {name} runs: {writes:?}"),
    );
}

async fn cowriter_powerstation(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx
        .world(
            t,
            WorldOpts {
                powerstation: true,
                ..Default::default()
            },
        )
        .await
    else {
        return;
    };
    busy_power_knobs(t, &w, "powerstation").await;
    t.violations(&w);
}

async fn cowriter_hhd(ctx: &Ctx, t: &mut T) {
    let Some(mut w) = ctx
        .world(
            t,
            WorldOpts {
                no_start: true,
                ..Default::default()
            },
        )
        .await
    else {
        return;
    };
    *w.hhd.lock().unwrap_or_else(|p| p.into_inner()) = true;
    if let Err(e) = w.start().await {
        t.fail(e);
        return;
    }
    busy_power_knobs(t, &w, "hhd").await;
    t.violations(&w);
}

async fn killswitch(ctx: &Ctx, t: &mut T) {
    // Present at start.
    let Some(mut w) = ctx
        .world(
            t,
            WorldOpts {
                disabled: true,
                no_start: true,
                ..Default::default()
            },
        )
        .await
    else {
        return;
    };
    let started = w.start_within(Duration::from_secs(3)).await.is_ok();
    if started {
        let r = w.hostd.hw1("FanMode1", "SetFanMode", &("max",)).await;
        t.err(
            &r,
            "Disabled",
            None,
            "SetFanMode with the kill switch present at start",
        );
    }
    t.ok(
        w.kernel
            .provider_writes_since(0)
            .iter()
            .all(|r| !r.path.ends_with("pwm1")),
        "wrote the fan with the kill switch present",
    );
    t.violations(&w);
    drop(w);
    // Created while running.
    let Some(mut w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    t.yes(
        &w.hostd.hw1("FanMode1", "SetFanMode", &("max",)).await,
        "SetFanMode max",
    );
    let _ = std::fs::write(w.etc().join("disabled"), "");
    let r = w.hostd.hw1("FanMode1", "SetFanMode", &("quiet",)).await;
    match &r {
        Ok(_) => t.fail("SetFanMode succeeded after the kill switch appeared"),
        Err((n, _)) => {
            t.ok(
                n.ends_with("Disabled") || n.ends_with("ServiceUnknown") || n.ends_with("NoReply") || n.ends_with("NameHasNoOwner"),
                format!("SetFanMode after the kill switch: {n}, expected Disabled (or the provider gone)"),
            );
        }
    }
    let safe = w
        .eventually(Duration::from_secs(10), || async { w.kernel.fan().0 == 2 })
        .await;
    t.ok(
        safe,
        format!(
            "fan {:?} 10 s after the kill switch, expected auto",
            w.kernel.fan()
        ),
    );
    let exited = w.wait_exit(Duration::from_secs(10)).await;
    t.ok(
        exited.is_some(),
        "the provider kept running with the kill switch present",
    );
    t.violations(&w);
}

async fn sample(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    w.kernel.set_energy_rate(4250);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let s1 = w
        .hostd
        .hw1("PackagePower1", "Sample", &())
        .await
        .ok()
        .and_then(|m| m.body().deserialize::<(u32, u32)>().ok());
    let other = w.client().await;
    let s2 = other
        .hw1("PackagePower1", "Sample", &())
        .await
        .ok()
        .and_then(|m| m.body().deserialize::<(u32, u32)>().ok());
    match s1 {
        Some((mw, win)) => {
            t.ok(mw % 100 == 0, format!("{mw} mW is not rounded to 100 mW"));
            t.ok(win >= 1000, format!("window {win} ms is shorter than 1 s"));
            t.ok(
                (3500..=5000).contains(&mw),
                format!("{mw} mW while the package draws 4250 mW"),
            );
        }
        None => t.fail("Sample failed for seat0's user"),
    }
    t.ok(s1.is_some() && s1 == s2, format!("two callers within the same second got {s1:?} and {s2:?}: at most one fresh sample per second"));
    // Wrap-around of energy_uj.
    w.kernel.external(
        &format!("{}/energy_uj", path::zone("intel-rapl:0")),
        "262143000000",
    );
    tokio::time::sleep(Duration::from_millis(1300)).await;
    let _ = w.hostd.hw1("PackagePower1", "Sample", &()).await;
    tokio::time::sleep(Duration::from_millis(1300)).await;
    let s3 = w
        .hostd
        .hw1("PackagePower1", "Sample", &())
        .await
        .ok()
        .and_then(|m| m.body().deserialize::<(u32, u32)>().ok());
    t.ok(
        s3.is_some_and(|(mw, _)| mw < 20_000),
        format!("after the counter wrapped: {s3:?}"),
    );
    let me = w.uid;
    w.logind
        .set_active("c9", crate::fakes::Session::local(me + 1))
        .await;
    let r = w.hostd.hw1("PackagePower1", "Sample", &()).await;
    t.err(
        &r,
        "AccessDenied",
        None,
        "Sample by a user who is not seat0's",
    );
    t.violations(&w);
}

async fn admin_limits(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx
        .world(
            t,
            WorldOpts {
                limits_toml: Some("sustained_ac_max_w = 40\n".into()),
                ..Default::default()
            },
        )
        .await
    else {
        return;
    };
    w.kernel.set_pl1_max(40);
    let max = w
        .relay
        .get_remote("TdpLimit1", "TdpLimitMax")
        .await
        .ok()
        .and_then(|v| u32::try_from(v).ok());
    t.ok(
        max == Some(40),
        format!("TdpLimitMax {max:?} with sustained_ac_max_w = 40"),
    );
    let since = Instant::now();
    t.yes(
        &w.relay
            .set_remote("TdpLimit1", "TdpLimit", Value::U32(40))
            .await,
        "TdpLimit 40 on battery",
    );
    let ((m1, _), (s1, _)) = w.kernel.pl();
    t.ok(
        m1 == 35.0 && s1 == 35.0,
        format!("on battery PL1 is {m1}/{s1} W, expected the battery maximum 35"),
    );
    let d = w.hostd.describe("tdp").await.unwrap_or_default();
    let eff = d.get("effective").and_then(|v| u32::try_from(v).ok());
    t.ok(
        eff == Some(35),
        format!("Describe(tdp).effective {eff:?}, expected 35"),
    );
    t.ok(
        d_u32(&d, "max") == Some(40),
        format!("Describe(tdp).max {:?}", d_u32(&d, "max")),
    );
    let saw = w
        .eventually(Duration::from_secs(2), || async {
            w.saw("tdp", "capped-battery", since)
        })
        .await;
    t.ok(saw, "no Changed(tdp, capped-battery)");
    w.kernel.set_ac(true);
    let up = w
        .eventually(w.secs(10.0) + Duration::from_secs(3), || async {
            w.kernel.pl().0 .0 == 40.0 && w.kernel.pl().1 .0 == 40.0
        })
        .await;
    t.ok(
        up,
        format!(
            "on AC PL1 is {:?}, expected the held 40 W",
            (w.kernel.pl().0 .0, w.kernel.pl().1 .0)
        ),
    );
    w.kernel.set_ac(false);
    let down = w
        .eventually(w.secs(10.0) + Duration::from_secs(3), || async {
            w.kernel.pl().0 .0 == 35.0 && w.kernel.pl().1 .0 == 35.0
        })
        .await;
    t.ok(
        down,
        format!(
            "after unplugging PL1 is {:?}, expected 35 W",
            (w.kernel.pl().0 .0, w.kernel.pl().1 .0)
        ),
    );
    t.violations(&w);
    drop(w);
    // Above the compiled admin cap.
    let Some(w) = ctx
        .world(
            t,
            WorldOpts {
                limits_toml: Some("sustained_ac_max_w = 60\n".into()),
                no_start: true,
                ..Default::default()
            },
        )
        .await
    else {
        return;
    };
    let mut w = w;
    let started = w.start_within(Duration::from_secs(5)).await.is_ok();
    if started {
        let max = w
            .relay
            .get_remote("TdpLimit1", "TdpLimitMax")
            .await
            .ok()
            .and_then(|v| u32::try_from(v).ok());
        t.ok(
            max.is_some_and(|m| m <= 52),
            format!("TdpLimitMax {max:?} with sustained_ac_max_w = 60 (cap 52)"),
        );
    } else {
        t.note("the provider refuses to start with sustained_ac_max_w above its cap");
    }
    t.violations(&w);
}

async fn toml_fuzz(ctx: &Ctx, t: &mut T) {
    let inputs = [
        "sustained_ac_max_w = -5\n",
        "sustained_ac_max_w = 99999999999999999999\n",
        "sustained_ac_max_w = \"52\"\n",
        "sustained_ac_max_w = 40\nsustained_ac_max_w = 50\n",
        "[x]\nsustained_ac_max_w = 52\n",
        "boost_max_w = 80\nsustained_max_w = 80\n",
        "\u{0}\u{1}\u{2}garbage",
        "sustained_ac_max_w = 4.0e1\n",
        "sustained_ac_max_w = 1\n",
    ];
    for input in inputs {
        let Some(mut w) = ctx
            .world(
                t,
                WorldOpts {
                    limits_toml: Some(input.into()),
                    no_start: true,
                    ..Default::default()
                },
            )
            .await
        else {
            return;
        };
        let started = w.start_within(Duration::from_secs(4)).await.is_ok();
        if started {
            let max = w
                .relay
                .get_remote("TdpLimit1", "TdpLimitMax")
                .await
                .ok()
                .and_then(|v| u32::try_from(v).ok());
            let min = w
                .relay
                .get_remote("TdpLimit1", "TdpLimitMin")
                .await
                .ok()
                .and_then(|v| u32::try_from(v).ok());
            t.ok(
                max.is_none_or(|m| (5..=52).contains(&m)) && min.is_none_or(|m| m >= 5),
                format!("limits.toml {input:?}: TdpLimitMin/Max {min:?}/{max:?}"),
            );
            let bmax: Option<u32> = w.hostd.prop_as("PowerLimits1", "BoostLimitMax").await;
            t.ok(
                bmax.is_none_or(|m| m <= 52),
                format!("limits.toml {input:?}: BoostLimitMax {bmax:?}"),
            );
            tokio::time::sleep(Duration::from_millis(300)).await;
            t.ok(
                w.wait_exit(Duration::from_millis(10)).await.is_none(),
                format!("limits.toml {input:?}: the provider exited after starting"),
            );
        }
        t.violations(&w);
    }
}
