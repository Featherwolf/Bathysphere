// SPDX-License-Identifier: GPL-2.0-or-later
//! `system.power.conflicts` (§5.3): other power managers found as the user, from a fixed,
//! reviewed host table, plus the TdpLimit1 remotes registered with steamos-manager that are not
//! a Hw1 provider's (those are cooperative, §11.6). Co-writers in health come from the same
//! data.
//!
//! Detection is read-only and needs no privilege: installed unit files (file names only; hostd
//! never talks to the systemd system manager, §11.2), process names (`/proc/*/comm`), bus names
//! with an owner on the system bus (asked by the caller), and Decky plugins (`plugin.json` names
//! in `~/homebrew/plugins` and Decky's disabled list in `~/homebrew/settings/loader.json`).
//!
//! The spec places this table in bathys-system; it lives here until it moves there (see the
//! module report).

use std::collections::BTreeSet;
use std::path::Path;

use bathys_proto::hardware::Knob;
use bathys_proto::rpc::broker::{ConflictKind, PowerConflict};
use bathys_system::steamos_manager::{HwInterface, RemoteInfo};

use super::sysfs;

/// One host-table entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConflictDef {
    /// The §5.3 id.
    pub id: &'static str,
    /// Display name.
    pub name: &'static str,
    /// What it fights.
    pub kind: ConflictKind,
    /// Its systemd unit (system), if any.
    pub unit: Option<&'static str>,
    /// Process names (`comm`, at most 15 bytes) that mean it runs.
    pub comms: &'static [&'static str],
    /// A system-bus name it owns while it runs.
    pub bus: Option<&'static str>,
    /// A Decky plugin's `plugin.json` name.
    pub decky: Option<&'static str>,
    /// Plain-words guidance (≤ 300 chars).
    pub how: &'static str,
}

const DECKY_HOW: &str = "A Decky Loader plugin that sets the same power limits. Disable or remove it in Decky (its folder is in ~/homebrew/plugins).";

/// The v1.1 table (§5.3 ids, in order).
pub const TABLE: &[ConflictDef] = &[
    ConflictDef {
        id: "thermald",
        name: "Thermal daemon",
        kind: ConflictKind::Blocks,
        unit: Some("thermald.service"),
        comms: &["thermald"],
        bus: Some("org.freedesktop.thermald"),
        decky: None,
        how: "Intel's thermal service lowers the sustained power limit on its own, so limits set here may not hold while it runs. Turning it off is an administrator step.",
    },
    ConflictDef {
        id: "power-profiles-daemon",
        name: "Power Profiles",
        kind: ConflictKind::Cpu,
        unit: Some("power-profiles-daemon.service"),
        comms: &["power-profiles-"],
        bus: None,
        decky: None,
        how: "The desktop's power mode service sets the CPU's energy preference, so energy preference is left to it while it runs. Energy modes still work through it.",
    },
    ConflictDef {
        id: "tuned",
        name: "TuneD",
        kind: ConflictKind::Cpu,
        unit: Some("tuned.service"),
        comms: &["tuned"],
        bus: Some("com.redhat.tuned"),
        decky: None,
        how: "A system tuning service that sets the CPU's energy preference and governor, so energy preference is left to it while it runs.",
    },
    ConflictDef {
        id: "tuned-ppd",
        name: "TuneD power profiles",
        kind: ConflictKind::Cpu,
        unit: Some("tuned-ppd.service"),
        comms: &["tuned-ppd"],
        bus: None,
        decky: None,
        how: "TuneD's stand-in for the desktop's power mode service. Energy modes work through it; energy preference is left to TuneD while it runs.",
    },
    ConflictDef {
        id: "intel_lpmd",
        name: "Intel low-power daemon",
        kind: ConflictKind::Cpu,
        unit: Some("intel_lpmd.service"),
        comms: &["intel_lpmd"],
        bus: Some("org.freedesktop.intel_lpmd"),
        decky: None,
        how: "Intel's low-power service changes the energy preference and parks CPU cores during light work. Turning it off is an administrator step.",
    },
    ConflictDef {
        id: "powerstation",
        name: "PowerStation",
        kind: ConflictKind::Blocks,
        unit: Some("powerstation.service"),
        comms: &["powerstation", "PowerStation"],
        bus: Some("org.shadowblip.PowerStation"),
        decky: None,
        how: "A power service that sets the same power limits and accepts writes from any program. Turning it off is an administrator step.",
    },
    ConflictDef {
        id: "oxp3-tdp-sync",
        name: "TDP sync script",
        kind: ConflictKind::Blocks,
        unit: Some("oxp3-tdp-sync.service"),
        comms: &["oxp3-tdp-sync"],
        bus: None,
        decky: None,
        how: "A community script that copies one power limit into the other every few seconds. It is not needed with a hardware provider; turning it off is an administrator step.",
    },
    ConflictDef {
        id: "onex3-tdp",
        name: "onex3-tdp",
        kind: ConflictKind::Blocks,
        unit: Some("onex3-tdp.service"),
        comms: &["onex3-tdp"],
        bus: None,
        decky: None,
        how: "A script that sets the power limits. Turning it off is an administrator step.",
    },
    ConflictDef {
        id: "hhd",
        name: "Handheld Daemon",
        kind: ConflictKind::Blocks,
        unit: Some("hhd@.service"),
        comms: &["hhd"],
        bus: None,
        decky: None,
        how: "Handheld Daemon's TDP and fan control set the same limits and accept writes from any program. Turn off TDP and fan control in its settings.",
    },
    ConflictDef {
        id: "decky-simpledeckytdp",
        name: "SimpleDeckyTDP",
        kind: ConflictKind::Blocks,
        unit: None,
        comms: &[],
        bus: None,
        decky: Some("SimpleDeckyTDP"),
        how: DECKY_HOW,
    },
    ConflictDef {
        id: "decky-powercontrol",
        name: "PowerControl",
        kind: ConflictKind::Blocks,
        unit: None,
        comms: &[],
        bus: None,
        decky: Some("PowerControl"),
        how: DECKY_HOW,
    },
    ConflictDef {
        id: "decky-powertools",
        name: "PowerTools",
        kind: ConflictKind::Blocks,
        unit: None,
        comms: &[],
        bus: None,
        decky: Some("PowerTools"),
        how: DECKY_HOW,
    },
];

/// The system-bus names the table asks about (the caller checks `NameHasOwner`).
pub fn bus_names() -> impl Iterator<Item = &'static str> {
    TABLE.iter().filter_map(|d| d.bus)
}

/// Decky's process name.
const DECKY_LOADER: &str = "PluginLoader";

struct Decky {
    running: bool,
    plugins: BTreeSet<String>,
    disabled: BTreeSet<String>,
}

fn decky(home: Option<&Path>, procs: &[String]) -> Decky {
    let mut d =
        Decky { running: procs.iter().any(|p| p == DECKY_LOADER), plugins: BTreeSet::new(), disabled: BTreeSet::new() };
    let Some(home) = home else { return d };
    if let Ok(rd) = std::fs::read_dir(home.join("homebrew/plugins")) {
        for e in rd.filter_map(|e| e.ok()) {
            let json = sysfs::read_text(&e.path().join("plugin.json"))
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
            if let Some(name) = json.as_ref().and_then(|v| v.get("name")).and_then(|n| n.as_str()) {
                d.plugins.insert(name.to_owned());
            }
        }
    }
    if let Some(v) = sysfs::read_text(&home.join("homebrew/settings/loader.json"))
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
    {
        if let Some(list) = v.get("disabled_plugins").and_then(|l| l.as_array()) {
            d.disabled.extend(list.iter().filter_map(|x| x.as_str().map(str::to_owned)));
        }
    }
    d
}

/// What detection needs.
pub struct Inputs<'a> {
    /// The filesystem root (unit files, `/proc`).
    pub root: &'a Path,
    /// The user's home (Decky).
    pub home: Option<&'a Path>,
    /// System-bus names (of [`bus_names`]) that have an owner now.
    pub owned: &'a BTreeSet<String>,
    /// steamos-manager's relayed interfaces and who serves them.
    pub remotes: &'a [RemoteInfo],
}

/// The `system.power.conflicts` result: one entry per manager found.
pub fn detect(i: &Inputs<'_>) -> Vec<PowerConflict> {
    let procs = sysfs::process_names(i.root);
    let decky = decky(i.home, &procs);
    let mut out = Vec::new();
    for d in TABLE {
        let (found, active) = if let Some(name) = d.decky {
            let installed = decky.plugins.contains(name);
            (installed, installed && decky.running && !decky.disabled.contains(name))
        } else {
            let running =
                d.comms.iter().any(|c| procs.iter().any(|p| p == c)) || d.bus.is_some_and(|b| i.owned.contains(b));
            (running || d.unit.is_some_and(|u| sysfs::unit_installed(i.root, u)), running)
        };
        if found {
            out.push(PowerConflict {
                id: d.id.to_owned(),
                name: d.name.to_owned(),
                kind: d.kind,
                unit: d.unit.map(str::to_owned),
                active,
                how: d.how.to_owned(),
            });
        }
    }
    for r in i.remotes {
        if r.interface != HwInterface::TdpLimit1.dbus_name() || r.cooperative {
            continue;
        }
        let Some(bus) = &r.bus_name else { continue };
        out.push(PowerConflict {
            id: format!("som-remote:{bus}"),
            name: format!("steamos-manager TDP remote {bus}"),
            kind: ConflictKind::Blocks,
            unit: None,
            active: r.has_owner == Some(true),
            how: "Another program serves Steam's TDP slider through steamos-manager and writes the power limits. Remove the package that installed it (a hardware provider replaces it).".to_owned(),
        });
    }
    out
}

/// The active co-writers of `knob` (health `coWriters`): power-limit fighters for `tdp` and
/// `boost`, energy-policy owners for `epp`, `energy` and `governor`, fan-writing daemons for
/// `fan`.
pub fn co_writers(knob: Knob, conflicts: &[PowerConflict]) -> Vec<String> {
    let pick = |f: &dyn Fn(&PowerConflict) -> bool| {
        conflicts.iter().filter(|c| c.active && f(c)).map(|c| c.id.clone()).collect()
    };
    match knob {
        Knob::Tdp | Knob::Boost => pick(&|c| c.kind == ConflictKind::Blocks),
        Knob::Epp | Knob::Energy | Knob::Governor => pick(&|c| c.kind == ConflictKind::Cpu),
        Knob::Fan => pick(&|c| c.id == "hhd" || c.id == "powerstation"),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn table_has_the_v1_1_ids_and_short_guidance() {
        let ids: Vec<&str> = TABLE.iter().map(|d| d.id).collect();
        assert_eq!(ids, bathys_proto::rpc::broker::POWER_CONFLICT_IDS);
        for d in TABLE {
            assert!(d.how.chars().count() <= 300, "{}", d.id);
            assert!(d.comms.iter().all(|c| c.len() <= 15), "{}: comm is at most 15 bytes", d.id);
        }
    }

    #[test]
    fn detects_units_processes_buses_decky_and_remotes() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("root");
        let home = d.path().join("home");
        fs::create_dir_all(root.join("usr/lib/systemd/system")).unwrap();
        fs::write(root.join("usr/lib/systemd/system/thermald.service"), "").unwrap();
        fs::write(root.join("usr/lib/systemd/system/tuned.service"), "").unwrap();
        fs::create_dir_all(root.join("proc/42")).unwrap();
        fs::write(root.join("proc/42/comm"), "tuned\n").unwrap();
        fs::create_dir_all(root.join("proc/43")).unwrap();
        fs::write(root.join("proc/43/comm"), "PluginLoader\n").unwrap();
        fs::create_dir_all(home.join("homebrew/plugins/SimpleDeckyTDP")).unwrap();
        fs::write(home.join("homebrew/plugins/SimpleDeckyTDP/plugin.json"), r#"{"name":"SimpleDeckyTDP"}"#).unwrap();
        fs::create_dir_all(home.join("homebrew/plugins/PowerTools")).unwrap();
        fs::write(home.join("homebrew/plugins/PowerTools/plugin.json"), r#"{"name":"PowerTools"}"#).unwrap();
        fs::create_dir_all(home.join("homebrew/settings")).unwrap();
        fs::write(home.join("homebrew/settings/loader.json"), r#"{"disabled_plugins":["PowerTools"]}"#).unwrap();
        let owned: BTreeSet<String> = ["org.shadowblip.PowerStation".to_owned()].into();
        let remotes = vec![
            RemoteInfo {
                interface: HwInterface::TdpLimit1.dbus_name().into(),
                bus_name: Some("local.oxp3.Tdp".into()),
                has_owner: Some(true),
                cooperative: false,
            },
            RemoteInfo {
                interface: HwInterface::GpuPerformanceLevel1.dbus_name().into(),
                bus_name: Some("io.github.featherwolf.Bathysphere.Hw1.GpuPerformanceLevel1".into()),
                has_owner: Some(true),
                cooperative: true,
            },
        ];
        let c = detect(&Inputs { root: &root, home: Some(&home), owned: &owned, remotes: &remotes });
        let by = |id: &str| c.iter().find(|x| x.id == id).cloned();
        assert!(!by("thermald").unwrap().active, "installed, not running");
        assert!(by("tuned").unwrap().active);
        assert!(by("powerstation").unwrap().active, "its bus name has an owner");
        assert!(by("decky-simpledeckytdp").unwrap().active);
        assert!(!by("decky-powertools").unwrap().active, "disabled in Decky");
        assert!(by("hhd").is_none(), "not found at all");
        let r = by("som-remote:local.oxp3.Tdp").unwrap();
        assert!(r.active && r.kind == ConflictKind::Blocks);
        assert_eq!(
            c.iter().filter(|x| x.id.starts_with("som-remote:")).count(),
            1,
            "the provider's remote is cooperative"
        );
        assert_eq!(
            co_writers(Knob::Tdp, &c),
            vec!["powerstation", "decky-simpledeckytdp", "som-remote:local.oxp3.Tdp"]
        );
        assert_eq!(co_writers(Knob::Epp, &c), vec!["tuned"]);
        assert!(co_writers(Knob::ChargeLimit, &c).is_empty());
    }
}
