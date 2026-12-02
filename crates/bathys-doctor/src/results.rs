// SPDX-License-Identifier: GPL-2.0-or-later
//! Checklist results: each automatic item of the chosen kit gets a status from the kit v0 facts
//! and the binary probes. Items whose consent flags are off are `skip`, items for another device
//! are `na`, excluded items `excluded`, and automatic items no probe of this kit covers yet are
//! `skip`, saying so (`bathys doctor` and hostd's `doctor.run` run the same probes).

use std::collections::BTreeMap;

use bathys_proto::doctor::{CheckStatus, Item, ItemKind, ReportResult};
use serde_json::{json, Value};

use crate::binaries::Probe;
use crate::checklist::applies_to;
use crate::facts::Facts;

/// Decky plugin names the report may name (popular public plugins); others are only counted.
pub const DECKY_NAME_ALLOWLIST: &[&str] = &[
    "EnhancedGV",
    "OXP3Deck",
    "CSS Loader",
    "PowerTools",
    "SimpleDeckyTDP",
    "Decky Recorder",
    "Animation Changer",
    "ProtonDB Badges",
    "HLTB for Deck",
    "SteamGridDB",
    "AudioLoader",
    "MagicPods",
    "Storage Cleaner",
    "Bluetooth",
    "TabMaster",
    "Free Loader",
    "Wine Cellar",
    "Decky Framegen",
    "Junk Store",
    "Autoflatpaks",
];

/// Can `s` stand in a result's free text (`observed`) as it is? Not when the privacy rule (§10.1)
/// would take a dotted four-part number in it for an address: the redaction would write `[ip]`.
fn in_free_text(s: &str) -> bool {
    !bathys_proto::doctor::privacy_issues(&json!({ "observed": s }), true).iter().any(|p| p.contains("IP address"))
}

/// The `observed` text of an automatic item that no probe of this kit covers yet.
pub const NOT_PROBED: &str = "not probed automatically in this kit";

/// What the results are computed from.
pub struct Inputs<'a> {
    /// Kit v0 facts.
    pub facts: &'a Facts,
    /// Binary probes by id (`selftest`, `coldStart`, `memoryMax`, `mediaTiming`, `cdp`, `gamescope`,
    /// `home`, `homeMemory`, `install`, `hostd`).
    pub probes: &'a BTreeMap<String, Probe>,
    /// Resolved consent.
    pub consent: &'a BTreeMap<String, bool>,
}

fn r(
    id: &str,
    run: &str,
    status: CheckStatus,
    expected: &str,
    observed: impl Into<String>,
    data: Value,
    ms: u64,
) -> ReportResult {
    ReportResult {
        id: id.to_owned(),
        run: run.to_owned(),
        status,
        expected: expected.to_owned(),
        observed: observed.into(),
        data,
        ms,
    }
}

fn section(f: &Facts, k: &str) -> Value {
    f.data.get(k).cloned().unwrap_or(Value::Null)
}

fn yn(b: bool) -> &'static str {
    if b {
        "yes"
    } else {
        "no"
    }
}

/// The result of one item, or `None` for human-only items (their answers are in `answers`).
pub fn result_for(item: &Item, inp: &Inputs<'_>, run: &str) -> Option<ReportResult> {
    let f = inp.facts;
    let s = &f.s;
    let expected = item.pass.clone().unwrap_or_else(|| "recorded".into());
    let id = item.id.as_str();
    let ms = |k: &str| f.timings.iter().find(|t| t.0 == k).map_or(0, |t| t.1);
    if item.kind == ItemKind::Excluded {
        return Some(r(
            id,
            run,
            CheckStatus::Excluded,
            &expected,
            "never run on a tester's device (SPEC §10.1)",
            json!({}),
            0,
        ));
    }
    if item.kind == ItemKind::Guided {
        return None;
    }
    if !applies_to(item, &s.profile) {
        return Some(r(
            id,
            run,
            CheckStatus::Na,
            &expected,
            format!("not for this device ({})", s.profile),
            json!({}),
            0,
        ));
    }
    let missing: Vec<&String> =
        item.consent.iter().filter(|c| !inp.consent.get(*c).copied().unwrap_or(false)).collect();
    if !missing.is_empty() {
        let m: Vec<&str> = missing.iter().map(|s| s.as_str()).collect();
        return Some(r(
            id,
            run,
            CheckStatus::Skip,
            &expected,
            format!("needs consent: {}", m.join(", ")),
            json!({"missingConsent": m}),
            0,
        ));
    }
    let from_probe = |k: &str| -> ReportResult {
        match inp.probes.get(k) {
            Some(p) => r(id, run, p.status, &expected, p.observed.clone(), p.data.clone(), p.ms),
            None => r(
                id,
                run,
                CheckStatus::Skip,
                &expected,
                "not run in this profile (needs Bathysphere's binaries)",
                json!({}),
                0,
            ),
        }
    };
    Some(match id {
        "K0" => {
            let obs = format!(
                "{}; {}, kernel {}; Steam {} {} ({}); display {}",
                s.device,
                s.os_label,
                s.kernel.as_deref().unwrap_or("?"),
                s.steam_kind.as_deref().unwrap_or("not found"),
                s.steam_branch.as_deref().unwrap_or("?"),
                s.bundler,
                s.display.map(|(w, h)| format!("{w}x{h}")).unwrap_or_else(|| "?".into())
            );
            let data = json!({"profile": s.profile, "device": section(f, "device"), "os": section(f, "os"),
                              "steam": {"kind": s.steam_kind, "branch": s.steam_branch, "clientVersion": s.steam_client_version, "clstamp": s.clstamp, "bundler": s.bundler, "confidence": s.bundler_confidence},
                              "display": section(f, "display"), "storage": section(f, "storage")});
            r(id, run, CheckStatus::Pass, &expected, obs, data, ms("device") + ms("os"))
        }
        "K1" => from_probe("install"),
        "K2" => r(id, run, CheckStatus::Skip, &expected, "runs after uninstall: bathys-verify-clean", json!({}), 0),
        "K3" => {
            let mut d = section(f, "decky");
            let named: Vec<&String> =
                s.decky_plugins.iter().filter(|p| DECKY_NAME_ALLOWLIST.contains(&p.as_str())).collect();
            let others = s.decky_plugins.len() - named.len();
            d["plugins"] = json!(named);
            d["otherPlugins"] = json!(others);
            let obs = if s.decky {
                format!(
                    "Decky installed ({} plugin(s)); nothing under ~/homebrew was opened for writing",
                    s.decky_plugins.len()
                )
            } else if s.decky_leftover {
                "Decky removed, its ~/homebrew folder remains".into()
            } else {
                "Decky not installed".into()
            };
            r(id, run, CheckStatus::Pass, &expected, obs, d, ms("decky"))
        }
        "HS1" => from_probe("hostd"),
        "HS2" => {
            let need = ["memory", "cpu", "pids"];
            let ctl_ok = need.iter().all(|n| s.cgroup_controllers.iter().any(|c| c == n));
            let st = match s.sandbox.as_str() {
                "full" if ctl_ok => CheckStatus::Pass,
                "full" | "reduced" => CheckStatus::Warn,
                "none" => CheckStatus::Fail,
                _ => CheckStatus::Error,
            };
            let obs = format!(
                "sandbox {}; bwrap --unshare-all {}; cgroup controllers {}",
                s.sandbox,
                s.bwrap_all,
                if s.cgroup_controllers.is_empty() { "unknown".into() } else { s.cgroup_controllers.join(" ") }
            );
            r(id, run, st, &expected, obs, section(f, "sandbox"), ms("sandbox"))
        }
        "HS3" => {
            let st = match s.landlock_status.as_str() {
                "available" => CheckStatus::Pass,
                "not-built" | "disabled" => CheckStatus::Fail,
                _ => CheckStatus::Error,
            };
            let obs = match s.landlock_abi {
                Some(a) => format!("Landlock ABI {a}"),
                None => format!("Landlock {}", s.landlock_status),
            };
            r(
                id,
                run,
                st,
                &expected,
                obs,
                json!({"abi": s.landlock_abi, "status": s.landlock_status, "lsm": s.lsm}),
                ms("sandbox"),
            )
        }
        "HS4" => {
            let sb = section(f, "sandbox");
            let selinux = sb["selinux"]["enforce"] == json!(1);
            let aa = sb["apparmor"]["restrictUnprivilegedUserns"] == json!(1);
            let st = if selinux || aa { CheckStatus::Warn } else { CheckStatus::Pass };
            r(
                id,
                run,
                st,
                &expected,
                format!("LSMs: {}", if s.lsm.is_empty() { "unknown".into() } else { s.lsm.join(",") }),
                json!({"lsm": sb["lsm"], "apparmor": sb["apparmor"], "selinux": sb["selinux"], "yama": sb["yamaPtraceScope"]}),
                ms("sandbox"),
            )
        }
        "HS5" => from_probe("selftest"),
        "HS7" => from_probe("coldStart"),
        "HS8" => from_probe("memoryMax"),
        "HS9" => from_probe("mediaTiming"),
        "SO5" => from_probe("homeMemory"),
        "L0-1" => {
            let mut d = section(f, "steamosManager");
            d["writes"] = json!(
                "only hostd calls hardware backends (SPEC §1): the read-set-restore check runs in hostd's doctor.run"
            );
            let (st, obs) = if s.som_running == "yes" {
                (CheckStatus::Pass, format!("steamos-manager answers; interfaces: {}", s.som_interfaces.join(" ")))
            } else if !s.som_binary && s.som_package.is_none() {
                (CheckStatus::Na, "steamos-manager is not installed".to_owned())
            } else if s.mode == "game" {
                (CheckStatus::Fail, "steamos-manager is installed but not on the session bus in Game Mode".to_owned())
            } else {
                (CheckStatus::Warn, "steamos-manager is installed but not running (normal in Desktop Mode)".to_owned())
            };
            r(id, run, st, &expected, obs, d, ms("steamos-manager"))
        }
        "L0-3" => {
            let som = section(f, "steamosManager");
            let ps = f.data.get("services").map(|v| v["powerstation"]["busOwned"].clone()).unwrap_or(Value::Null);
            let obs = format!(
                "relayed: {}; remotes.d files: {}",
                if s.som_relayed.is_empty() { "none".into() } else { s.som_relayed.join(" ") },
                som["remotes"].as_array().map_or(0, Vec::len)
            );
            r(
                id,
                run,
                CheckStatus::Pass,
                &expected,
                obs,
                json!({"relayed": s.som_relayed, "remotes": som["remotes"], "powerstationOnSystemBus": ps, "hw1Remotes": f.data.get("phaseH").map(|p| p["hw1"]["remotes"].clone())}),
                ms("steamos-manager"),
            )
        }
        "L0-5" | "L1-5" => from_probe("gamescope"),
        "L0-8" => {
            let gs = section(f, "gamescope");
            r(
                id,
                run,
                CheckStatus::Pass,
                &expected,
                match s.gamescope_version.as_deref() {
                    // In free text a four-part version is an address to the privacy pass (§10.1);
                    // data.version keeps it.
                    Some(v) if !in_free_text(v) => {
                        "gamescope found (its version is in data.version); Lua script folders recorded".to_owned()
                    }
                    v => format!("gamescope {}; Lua script folders recorded", v.unwrap_or("not found")),
                },
                json!({"version": s.gamescope_version, "luaScripts": gs["luaScripts"]}),
                ms("gamescope"),
            )
        }
        "L0-12" => {
            let has = |i: &str| s.som_interfaces.iter().any(|x| x == i);
            let d = json!({"batteryChargeLimit1": has("BatteryChargeLimit1"), "fanControl1": has("FanControl1"), "performanceProfile1": has("PerformanceProfile1"), "steamosManagerRunning": s.som_running});
            r(
                id,
                run,
                CheckStatus::Pass,
                &expected,
                format!("charge limit interface: {}", yn(has("BatteryChargeLimit1"))),
                d,
                ms("steamos-manager"),
            )
        }
        "L1-9" => r(
            id,
            run,
            CheckStatus::Skip,
            &expected,
            "changes InputPlumber's mode, which Bathysphere never does itself (SPEC §8.4)",
            json!({}),
            0,
        ),
        "L1-10" => {
            let svc = f.data.get("services").map(|v| v["inputplumber"].clone()).unwrap_or(Value::Null);
            r(
                id,
                run,
                CheckStatus::Pass,
                &expected,
                format!("InputPlumber running: {}", s.inputplumber_active.map_or("unknown", yn)),
                svc,
                ms("services"),
            )
        }
        "L1-13" => from_probe("home"),
        "L2-1" => from_probe("cdp"),
        "G5" => {
            let oxp3 = s.dmi_vendor.as_deref() == Some("ONE-NETBOOK")
                && s.dmi_product.as_deref().is_some_and(|p| p.starts_with("ONEXPLAYER 3"));
            r(
                id,
                run,
                CheckStatus::Pass,
                &expected,
                if oxp3 { "this is an ONEXPLAYER 3" } else { "not an ONEXPLAYER 3" },
                json!({"oxp3": oxp3, "vendor": s.dmi_vendor, "product": s.dmi_product, "board": s.dmi_board}),
                ms("device"),
            )
        }
        "G6" | "H4" => {
            let p = section(f, "power");
            let world = count_world_readable(&p);
            r(
                id,
                run,
                CheckStatus::Pass,
                &expected,
                format!("{} power files recorded, {} readable by every user", world.0, world.1),
                json!({"power": p, "phaseH": section(f, "phaseH")}),
                ms("power") + ms("battery"),
            )
        }
        "G8" => {
            let n = f.data.get("session").map(|s| s["processes"]["polkitAgent"].clone()).unwrap_or(json!(0));
            r(
                id,
                run,
                CheckStatus::Pass,
                &expected,
                format!("polkit agent processes: {n}"),
                json!({"polkitAgents": n, "mode": s.mode}),
                ms("session"),
            )
        }
        "H1" => {
            let h = f.data.get("phaseH").map(|p| p["hw1"].clone()).unwrap_or(Value::Null);
            let obs = if s.hw1_present {
                format!(
                    "provider {} {} (API {})",
                    h["providerName"].as_str().unwrap_or("?"),
                    h["providerVersion"].as_str().unwrap_or("?"),
                    h["apiVersion"]
                )
            } else {
                "no Hw1 provider installed (optional)".into()
            };
            let st = if s.hw1_present && h["problems"].as_array().is_some_and(|a| !a.is_empty()) {
                CheckStatus::Warn
            } else {
                CheckStatus::Pass
            };
            r(id, run, st, &expected, obs, h, ms("phaseH"))
        }
        "H2" => {
            let p = f.data.get("phaseH").map(|p| p["powerProfilesDaemon"].clone()).unwrap_or(Value::Null);
            r(
                id,
                run,
                CheckStatus::Pass,
                &expected,
                format!(
                    "power-profiles-daemon: {}",
                    match s.ppd_owned {
                        Some(true) => "present",
                        Some(false) => "absent",
                        None => "unknown",
                    }
                ),
                json!({"daemon": p, "service": f.data.get("services").map(|v| v["powerProfilesDaemon"].clone())}),
                ms("phaseH"),
            )
        }
        "H3" => {
            let mut l = f.data.get("phaseH").map(|p| p["logind"].clone()).unwrap_or(Value::Null);
            let (st, obs) = match (s.logind_ok, s.logind_unknown.as_deref()) {
                (Some(true), _) => (CheckStatus::Pass, "seat0's active session is this user's local active session"),
                (Some(false), _) => (
                    CheckStatus::Warn,
                    "seat0's active session is not this user's local active session (SSH, greeter or another user)",
                ),
                // Nothing to ask (a container, a chroot): not this device's answer.
                (None, Some("no-system-bus")) => (CheckStatus::Na, "no system bus here, so logind was not asked"),
                (None, Some("not-running")) => (CheckStatus::Na, "logind is not running on the system bus"),
                (None, _) => (CheckStatus::Error, "logind is on the system bus but did not answer"),
            };
            if l.is_null() {
                l = json!({"unknown": s.logind_unknown});
            }
            r(id, run, st, &expected, obs, l, ms("phaseH"))
        }
        "K4" => {
            let st = if matches!(s.port8080.as_str(), "any" | "other") { CheckStatus::Fail } else { CheckStatus::Pass };
            r(
                id,
                run,
                st,
                &expected,
                format!(
                    "debug switch: {} (likely from {}), port 8080: {}",
                    yn(s.debug_flag),
                    s.debug_flag_creator,
                    s.port8080
                ),
                json!({"debugFlag": section(f, "debugFlag"), "ports": section(f, "ports")}),
                ms("debugflag"),
            )
        }
        "K5" => {
            let st = if s.restart_safe == Some(false) || s.tracker_lines.is_some_and(|l| l > 0) {
                CheckStatus::Warn
            } else {
                CheckStatus::Pass
            };
            r(
                id,
                run,
                st,
                &expected,
                format!(
                    "quick-exit count {}, restart safe now: {}",
                    s.tracker_lines.map_or("?".into(), |l| l.to_string()),
                    s.restart_safe.map_or("unknown (Steam not running)", yn)
                ),
                section(f, "shortSessionTracker"),
                ms("tracker"),
            )
        }
        _ => r(id, run, CheckStatus::Skip, &expected, NOT_PROBED, json!({}), 0),
    })
}

fn count_world_readable(v: &Value) -> (u64, u64) {
    let mut n = (0, 0);
    fn walk(v: &Value, n: &mut (u64, u64)) {
        match v {
            Value::Object(m) => {
                if m.get("exists") == Some(&json!(true)) && m.contains_key("mode") {
                    n.0 += 1;
                    if m.get("worldReadable") == Some(&json!(true)) {
                        n.1 += 1;
                    }
                }
                m.values().for_each(|x| walk(x, n));
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, n)),
            _ => {}
        }
    }
    walk(v, &mut n);
    n
}
