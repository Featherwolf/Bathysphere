// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! Identity, introspection against `schemas/hw1.xml`, remote names, knobs and their
//! `Describe`, the DMI gate (SPEC §11.5, §11.6, §11.7).

use std::time::Duration;

use super::{check, Check, Ctx, T};
use crate::kernel::TreeOpts;
use crate::schema;
use crate::world::{d_bool, d_str, d_u32, World, WorldOpts, MAIN, PATH, REMOTES};

pub fn checks() -> Vec<Check> {
    vec![
        check!("contract.identity", "ApiVersion 1, ProviderName, semver ProviderVersion, DeviceId (§11.5)", identity),
        check!("contract.introspection", "the exported objects equal schemas/hw1.xml (§11.5)", introspection),
        check!("contract.remotes", "four remote names, owned by the provider, answering Ping at / and their properties (§11.6)", remotes),
        check!("contract.knobs", "Knobs, Describe keys, unknown knobs, bounds inside the hard limits and the device envelope (§11.3)", knobs),
        check!("contract.device-gate", "nothing is exported without an exact DMI match (§11.7)", device_gate),
    ]
}

fn slug(s: &str, max: usize) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= max
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

fn semver(s: &str) -> bool {
    let core = s.split(['-', '+']).next().unwrap_or("");
    let n: Vec<&str> = core.split('.').collect();
    s.len() <= 64
        && n.len() == 3
        && n.iter().all(|x| {
            !x.is_empty()
                && x.bytes().all(|c| c.is_ascii_digit())
                && (*x == "0" || !x.starts_with('0'))
        })
}

async fn identity(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let c = &w.hostd;
    let api: Option<u32> = c.prop_as("Provider1", "ApiVersion").await;
    t.ok(api == Some(1), format!("ApiVersion is {api:?}, expected 1"));
    let name: Option<String> = c.prop_as("Provider1", "ProviderName").await;
    t.ok(
        name.as_deref().is_some_and(|n| slug(n, 32)),
        format!("ProviderName {name:?} does not match ^[a-z0-9][a-z0-9-]{{0,31}}$"),
    );
    if let Some(n) = &name {
        if *n != w.spec.name {
            t.note(format!(
                "ProviderName {n:?}; the suite used {:?} for /etc, /var/lib and /run",
                w.spec.name
            ));
        }
    }
    let ver: Option<String> = c.prop_as("Provider1", "ProviderVersion").await;
    t.ok(
        ver.as_deref().is_some_and(semver),
        format!("ProviderVersion {ver:?} is not semver 2.0"),
    );
    let dev: Option<String> = c.prop_as("Provider1", "DeviceId").await;
    t.ok(
        dev.as_deref() == Some("onexplayer-3"),
        format!("DeviceId {dev:?}, expected \"onexplayer-3\" on this device"),
    );
    t.violations(&w);
}

async fn introspect(w: &World, dest: &str, path: &str) -> Result<String, String> {
    let m = w
        .hostd
        .call(
            dest,
            path,
            "org.freedesktop.DBus.Introspectable",
            "Introspect",
            &(),
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
    m.body().deserialize::<String>().map_err(|e| e.to_string())
}

async fn introspection(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let want = schema::schema();
    let main = match introspect(&w, MAIN, PATH).await {
        Ok(x) => schema::parse(&x),
        Err(e) => {
            t.fail(format!("Introspect {PATH}: {e}"));
            return;
        }
    };
    t.ok(
        main.children.iter().any(|c| c == "SteamOSManager"),
        format!(
            "{PATH} lists no child node SteamOSManager (children: {:?})",
            main.children
        ),
    );
    let mut objects = vec![("", main.objects.get("").cloned().unwrap_or_default())];
    // The child, through each remote name (steamos-manager reaches it that way).
    for iface in want.objects["SteamOSManager"].keys() {
        let short = iface.rsplit('.').next().unwrap_or("");
        let dest = format!("{MAIN}.{short}");
        match introspect(&w, &dest, REMOTES).await {
            Ok(x) => {
                let got = schema::parse(&x)
                    .objects
                    .get("")
                    .cloned()
                    .unwrap_or_default();
                if let Some(members) = got.get(iface) {
                    objects.push(("SteamOSManager", [(iface.clone(), members.clone())].into()));
                } else {
                    t.fail(format!("{iface} missing at {REMOTES} through {dest}"));
                }
            }
            Err(e) => t.fail(format!("Introspect {REMOTES} through {dest}: {e}")),
        }
    }
    let std_ifaces = [
        "org.freedesktop.DBus.Properties",
        "org.freedesktop.DBus.Introspectable",
        "org.freedesktop.DBus.Peer",
    ];
    let mut compared = 0;
    for (obj, got) in &objects {
        for (iface, wm) in &want.objects[*obj] {
            let Some(gm) = got.get(iface) else {
                if obj.is_empty() {
                    t.fail(format!("{iface} missing at {PATH}"));
                }
                continue;
            };
            let (bad, extra) = schema::compare(iface, wm, gm);
            compared += wm.len();
            for b in bad {
                t.fail(b);
            }
            for e in extra {
                t.note(e);
            }
        }
        for iface in got.keys() {
            if !want.objects[*obj].contains_key(iface) && !std_ifaces.contains(&iface.as_str()) {
                t.note(format!(
                    "extra interface {iface} at {}",
                    if obj.is_empty() { PATH } else { REMOTES }
                ));
            }
        }
    }
    t.note(format!("{compared} of 60 schema members compared"));
}

async fn remotes(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let main = w.owner(MAIN).await;
    for (iface, prop) in [
        ("TdpLimit1", "TdpLimitMax"),
        ("GpuPerformanceLevel1", "AvailableGpuPerformanceLevels"),
        ("GpuPowerProfile1", "AvailableGpuPowerProfiles"),
        ("BatteryChargeLimit1", "SuggestedMinimumLimit"),
    ] {
        let name = format!("{MAIN}.{iface}");
        let owner = w.owner(&name).await;
        if !t.ok(
            owner.is_some(),
            format!("{name} is not owned on a device where {iface} works"),
        ) {
            continue;
        }
        t.ok(owner == main, format!("{name} is owned by {owner:?}, the main name by {main:?}: one connection must own all"));
        // steamos-manager registers a remote after a Ping at "/".
        let ping = w
            .relay
            .call(&name, "/", "org.freedesktop.DBus.Peer", "Ping", &())
            .await;
        t.yes(&ping, &format!("Ping {name} at /"));
        let got = w.relay.get_remote(iface, prop).await;
        t.yes(&got, &format!("Get {iface}.{prop} through {name}"));
    }
    let max: Option<u32> = w
        .relay
        .get_remote("TdpLimit1", "TdpLimitMax")
        .await
        .ok()
        .and_then(|v| u32::try_from(v).ok());
    let min: Option<u32> = w
        .relay
        .get_remote("TdpLimit1", "TdpLimitMin")
        .await
        .ok()
        .and_then(|v| u32::try_from(v).ok());
    t.ok(
        (min, max) == (Some(5), Some(35)),
        format!("TdpLimitMin/Max {min:?}/{max:?}, expected 5/35 W without an admin file"),
    );
    let sugg: Option<i32> = w
        .relay
        .get_remote("BatteryChargeLimit1", "SuggestedMinimumLimit")
        .await
        .ok()
        .and_then(|v| i32::try_from(v).ok());
    t.ok(
        sugg == Some(50),
        format!("SuggestedMinimumLimit {sugg:?}, expected 50"),
    );
    let levels = w
        .relay
        .get_remote("GpuPerformanceLevel1", "AvailableGpuPerformanceLevels")
        .await
        .ok()
        .and_then(|v| Vec::<String>::try_from(v).ok());
    t.ok(
        levels.as_deref() == Some(&["auto".to_string(), "manual".to_string()][..]),
        format!("AvailableGpuPerformanceLevels {levels:?}"),
    );
    let gmin = w
        .relay
        .get_remote("GpuPerformanceLevel1", "ManualGpuClockMin")
        .await
        .ok()
        .and_then(|v| u32::try_from(v).ok());
    let gmax = w
        .relay
        .get_remote("GpuPerformanceLevel1", "ManualGpuClockMax")
        .await
        .ok()
        .and_then(|v| u32::try_from(v).ok());
    t.ok(
        (gmin, gmax) == (Some(crate::kernel::RPN), Some(crate::kernel::RP0)),
        format!("ManualGpuClockMin/Max {gmin:?}/{gmax:?}, expected rpn/rp0 100/2300"),
    );
    t.violations(&w);
}

pub(crate) const ALL_KNOBS: [&str; 12] = [
    "tdp",
    "gpu",
    "gpuPowerProfile",
    "chargeLimit",
    "boost",
    "epp",
    "cpuLimits",
    "socBalance",
    "gpuRange",
    "fan",
    "chargeBehaviour",
    "packagePower",
];
pub(crate) const LEASED: [&str; 7] = [
    "boost",
    "epp",
    "cpuLimits",
    "socBalance",
    "gpuRange",
    "fan",
    "chargeBehaviour",
];

async fn knobs(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let c = &w.hostd;
    let knobs: Option<Vec<String>> = c.prop_as("Provider1", "Knobs").await;
    t.ok(
        knobs.as_deref() == Some(&ALL_KNOBS.map(String::from)[..]),
        format!("Knobs is {knobs:?}, expected every knob in §11.2 order on a full device"),
    );
    for k in ALL_KNOBS {
        let d = match c.describe(k).await {
            Ok(d) => d,
            Err(e) => {
                t.fail(format!("Describe({k}): {e:?}"));
                continue;
            }
        };
        t.ok(
            d_bool(&d, "available") == Some(true),
            format!("Describe({k}).available is {:?}", d_bool(&d, "available")),
        );
        t.ok(
            d_str(&d, "reason").as_deref() == Some(""),
            format!(
                "Describe({k}).reason is {:?}, expected \"\"",
                d_str(&d, "reason")
            ),
        );
        t.ok(
            d.contains_key("overridden"),
            format!("Describe({k}) has no overridden key"),
        );
        if LEASED.contains(&k) {
            t.ok(
                d_str(&d, "lease").as_deref() == Some(""),
                format!(
                    "Describe({k}).lease is {:?}, expected \"\" with no holder",
                    d_str(&d, "lease")
                ),
            );
        }
        let (lo, hi) = (d_u32(&d, "min"), d_u32(&d, "max"));
        let env: Option<(u32, u32)> = match k {
            "tdp" => Some((5, 35)),
            "boost" => Some((5, 52)),
            "cpuLimits" => Some((30, 100)),
            "socBalance" => Some((1, 5)),
            "chargeLimit" => Some((50, 100)),
            "gpuRange" | "gpu" => Some((crate::kernel::RPN, crate::kernel::RP0)),
            _ => None,
        };
        if let Some((elo, ehi)) = env {
            t.ok(
                lo.is_some() && hi.is_some(),
                format!("Describe({k}) has no min/max"),
            );
            if let (Some(lo), Some(hi)) = (lo, hi) {
                t.ok(lo >= elo && hi <= ehi && lo <= hi, format!("Describe({k}) bounds [{lo}, {hi}] outside the device envelope [{elo}, {ehi}]"));
                if k == "tdp" || k == "boost" {
                    t.ok(
                        (3..=60).contains(&lo) && (3..=60).contains(&hi),
                        format!("{k} bounds outside the RAPL hard limits 3..60 W"),
                    );
                }
            }
            t.ok(
                d_str(&d, "source").is_some_and(|s| !s.is_empty()),
                format!("Describe({k}) cites no source"),
            );
        }
    }
    let bad = c.describe("nonsense").await;
    t.err(&bad, "InvalidArgs", None, "Describe(\"nonsense\")");
    t.violations(&w);
}

async fn device_gate(ctx: &Ctx, t: &mut T) {
    for (vendor, product) in [
        ("Valve", "Jupiter"),
        ("ONE-NETBOOK", "ONEXPLAYER 3 PRO"),
        ("ONE-NETBOOK", "onexplayer 3"),
    ] {
        let opts = WorldOpts {
            tree: TreeOpts {
                vendor: vendor.into(),
                product: product.into(),
                ..Default::default()
            },
            no_start: true,
            ..Default::default()
        };
        let Some(mut w) = ctx.world(t, opts).await else {
            return;
        };
        // Expected: it exits or never owns the name.
        let owned = w.start_within(Duration::from_secs(3)).await.is_ok();
        t.ok(
            !owned,
            format!("the provider exported {MAIN} on DMI {vendor:?} / {product:?}"),
        );
        t.ok(
            w.kernel.provider_writes_since(0).is_empty(),
            format!("the provider wrote sysfs on DMI {vendor:?} / {product:?}"),
        );
        t.violations(&w);
    }
}
