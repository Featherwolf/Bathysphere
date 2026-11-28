// SPDX-License-Identifier: GPL-2.0-or-later
//! Power-control files (permissions; values of world-readable files only), battery, display,
//! free space, and the Phase H reads of SPEC §10.1. Nothing here writes.

use std::path::Path;

use serde_json::{json, Value};

use super::host::unit_active;
use super::Ctx;
use crate::bus::{parse_introspection, BusKind};
use crate::fsx::{self, file_fact, first_line};

fn fact(c: &Ctx<'_>, logical: &str, with_value: bool) -> Option<Value> {
    let real = c.env.p(logical);
    (real.exists() || real.symlink_metadata().is_ok()).then(|| file_fact(&real, logical, c.env.uid, with_value, None))
}

fn fact_g(c: &Ctx<'_>, logical: &str, with_value: bool) -> Option<Value> {
    let real = c.env.p(logical);
    let group_file = c.env.p("/etc/group");
    let user = c.env.user.clone();
    let g = move |gid: u32| fsx::group_name(&group_file, gid, &user);
    (real.exists() || real.symlink_metadata().is_ok())
        .then(|| file_fact(&real, logical, c.env.uid, with_value, Some(&g)))
}

fn push(v: &mut Vec<Value>, x: Option<Value>) {
    if let Some(x) = x {
        v.push(x);
    }
}

pub(crate) fn power(c: &mut Ctx<'_>) {
    let mut rapl = Vec::new();
    let pc = "/sys/class/powercap";
    // Kit v0's order: the MSR zones (`intel-rapl:N`), then the MMIO ones.
    let mut zones: Vec<String> =
        fsx::list_dir(&c.env.p(pc)).into_iter().filter(|z| z.starts_with("intel-rapl:")).collect();
    zones.extend(fsx::list_dir(&c.env.p(pc)).into_iter().filter(|z| z.starts_with("intel-rapl-mmio:")));
    for z in zones {
        let zl = format!("{pc}/{z}");
        let name = first_line(&c.env.p(format!("{zl}/name")));
        let mut cons = Vec::new();
        for i in 0..4 {
            let base = format!("{zl}/constraint_{i}");
            if !c.env.p(format!("{base}_name")).exists() && !c.env.p(format!("{base}_power_limit_uw")).exists() {
                continue;
            }
            cons.push(json!({
                "index": i, "name": first_line(&c.env.p(format!("{base}_name"))),
                "maxPowerUw": fact_g(c, &format!("{base}_max_power_uw"), true),
                "powerLimitUw": fact_g(c, &format!("{base}_power_limit_uw"), true),
                "timeWindowUs": fact_g(c, &format!("{base}_time_window_us"), true),
            }));
        }
        // The energy counter is root-only on current kernels; only its permissions are recorded.
        rapl.push(json!({"zone": z, "name": name, "enabled": fact(c, &format!("{zl}/enabled"), true),
                         "energyUj": fact_g(c, &format!("{zl}/energy_uj"), false), "constraints": cons}));
    }
    let mut gpus = Vec::new();
    let drm = "/sys/class/drm";
    for card in fsx::list_dir(&c.env.p(drm)) {
        if !card.starts_with("card") || card.contains('-') {
            continue;
        }
        let mut files = Vec::new();
        for f in [
            "device/tile0/gt0/freq0/min_freq",
            "device/tile0/gt0/freq0/max_freq",
            "device/tile0/gt0/freq0/rp0_freq",
            "device/tile0/gt0/freq0/rpn_freq",
            "device/tile0/gt0/freq0/rpe_freq",
            "device/tile0/gt0/freq0/rpa_freq",
            "device/tile0/gt0/freq0/power_profile",
            "gt_min_freq_mhz",
            "gt_max_freq_mhz",
            "gt_RP0_freq_mhz",
            "gt_RPn_freq_mhz",
            "device/power_dpm_force_performance_level",
        ] {
            push(&mut files, fact_g(c, &format!("{drm}/{card}/{f}"), true));
        }
        // Multi-line tables: permissions only.
        for f in ["device/pp_od_clk_voltage", "device/pp_dpm_sclk", "device/pp_power_profile_mode"] {
            push(&mut files, fact(c, &format!("{drm}/{card}/{f}"), false));
        }
        if !files.is_empty() {
            gpus.push(json!({"card": card, "files": files}));
        }
    }
    let cpu = "/sys/devices/system/cpu";
    let policies = fsx::list_dir(&c.env.p(format!("{cpu}/cpufreq")))
        .iter()
        .filter(|p| p.starts_with("policy") && p[6..].bytes().all(|b| b.is_ascii_digit()) && p.len() > 6)
        .count();
    let mut cf = Vec::new();
    for f in [
        "cpufreq/policy0/scaling_driver",
        "cpufreq/policy0/scaling_governor",
        "cpufreq/policy0/scaling_available_governors",
        "cpufreq/policy0/energy_performance_preference",
        "cpufreq/policy0/energy_performance_available_preferences",
        "cpufreq/policy0/cpuinfo_max_freq",
        "cpufreq/policy0/scaling_max_freq",
        "cpufreq/boost",
        "intel_pstate/status",
        "intel_pstate/no_turbo",
        "intel_pstate/max_perf_pct",
        "intel_pstate/min_perf_pct",
        "amd_pstate/status",
        "smt/control",
    ] {
        push(&mut cf, fact_g(c, &format!("{cpu}/{f}"), true));
    }
    let mut hw = Vec::new();
    let mut names = Vec::new();
    for h in fsx::list_dir(&c.env.p("/sys/class/hwmon")) {
        if !h.starts_with("hwmon") {
            continue;
        }
        let base = format!("/sys/class/hwmon/{h}");
        let name = first_line(&c.env.p(format!("{base}/name")));
        names.push(name.clone().unwrap_or_default());
        let mut files = Vec::new();
        for f in [
            "power1_cap",
            "power1_cap_max",
            "power1_cap_min",
            "power2_cap",
            "power2_cap_max",
            "pwm1",
            "pwm1_enable",
            "fan1_input",
            "temp1_input",
        ] {
            push(&mut files, fact_g(c, &format!("{base}/{f}"), true));
        }
        hw.push(json!({"hwmon": h, "name": name, "files": files}));
    }
    c.f.s.hwmon_names = names;
    c.f.data.insert(
        "power".into(),
        json!({"rapl": rapl, "gpuClocks": gpus, "cpufreq": {"policies": policies, "files": cf},
               "platformProfile": {"current": fact(c, "/sys/firmware/acpi/platform_profile", true), "choices": fact(c, "/sys/firmware/acpi/platform_profile_choices", true)},
               "hwmon": hw}),
    );
}

pub(crate) fn battery(c: &mut Ctx<'_>) {
    let mut sup = Vec::new();
    let ps = "/sys/class/power_supply";
    for n in fsx::list_dir(&c.env.p(ps)) {
        let base = format!("{ps}/{n}");
        let ty = first_line(&c.env.p(format!("{base}/type"))).unwrap_or_default();
        // Batteries inside controllers and mice report scope=Device; they are skipped.
        if first_line(&c.env.p(format!("{base}/scope"))).as_deref() == Some("Device") {
            continue;
        }
        if !matches!(ty.as_str(), "Battery" | "Mains" | "USB" | "USB_C" | "USB_PD") {
            continue;
        }
        if ty == "Battery" {
            sup.push(json!({
                "name": n, "type": ty, "status": first_line(&c.env.p(format!("{base}/status"))),
                "capacityPercent": first_line(&c.env.p(format!("{base}/capacity"))).and_then(|v| v.parse::<i64>().ok()),
                "chargeControlEndThreshold": fact_g(c, &format!("{base}/charge_control_end_threshold"), true),
                "chargeControlStartThreshold": fact_g(c, &format!("{base}/charge_control_start_threshold"), true),
                "chargeBehaviour": fact_g(c, &format!("{base}/charge_behaviour"), true),
            }));
        } else {
            sup.push(json!({"name": n, "type": ty, "online": first_line(&c.env.p(format!("{base}/online"))).and_then(|v| v.parse::<i64>().ok())}));
        }
    }
    let mut power = c.f.data.remove("power").unwrap_or(json!({}));
    power["supplies"] = Value::Array(sup);
    c.f.data.insert("power".into(), power);
}

fn parse_mode(m: &str) -> Option<(u32, u32)> {
    let (w, h) = m.split_once('x')?;
    let h: String = h.chars().take_while(char::is_ascii_digit).collect();
    Some((w.parse().ok()?, h.parse().ok()?))
}

/// The X root window size of a local display (`:N`): a socket on this device, never a TCP
/// display (that would open a network connection).
pub fn x_root_size(display: &str) -> Option<(u32, u32)> {
    let n = display.strip_prefix(':')?.split('.').next()?;
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // x11rb's handshake has no timeout: a stopped or wedged server would block forever, so the
    // connection runs on its own thread and is abandoned after 3 s.
    let d = display.to_owned();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("x-root-size".into())
        .spawn(move || {
            let size = (|| {
                let (conn, screen) = x11rb::connect(Some(&d)).ok()?;
                let s = x11rb::connection::Connection::setup(&conn).roots.get(screen)?;
                Some((u32::from(s.width_in_pixels), u32::from(s.height_in_pixels)))
            })();
            let _ = tx.send(size);
        })
        .ok()?;
    rx.recv_timeout(std::time::Duration::from_secs(3)).ok().flatten()
}

pub(crate) fn display(c: &mut Ctx<'_>) {
    let mut cons = Vec::new();
    let mut panel = None;
    for n in fsx::list_dir(&c.env.p("/sys/class/drm")) {
        if !n.starts_with("card") || !n.contains('-') {
            continue;
        }
        let base = c.env.p("/sys/class/drm").join(&n);
        let st = first_line(&base.join("status"));
        // The EDID (which holds the panel's serial number) is never read.
        let mode = first_line(&base.join("modes"));
        if st.as_deref() == Some("connected") && (panel.is_none() || n.contains("eDP")) {
            panel = mode.as_deref().and_then(parse_mode);
        }
        cons.push(json!({"connector": n, "status": st, "preferredMode": mode}));
    }
    let (mut xr, mut xr_gs) = (None, None);
    if c.env.is_real() {
        if let Some(d) = c.env.var("DISPLAY") {
            xr = x_root_size(d);
        }
        if c.f.s.mode == "game"
            && c.f.s.gamescope_x_live == Some(true)
            && c.f.s.gamescope_x.as_deref() != c.env.var("DISPLAY")
        {
            xr_gs = c.f.s.gamescope_x.as_deref().and_then(x_root_size);
        }
    }
    // Handheld panels are often portrait (800x1280); Game Mode runs them landscape.
    let landscape = |(w, h): (u32, u32)| if h > w { (h, w) } else { (w, h) };
    c.f.s.display = xr_gs.or(if c.f.s.mode == "game" { xr } else { None }).or(panel.map(landscape));
    let fmt = |v: Option<(u32, u32)>| v.map(|(w, h)| format!("{w}x{h}"));
    c.f.data
        .insert("display".into(), json!({"connectors": cons, "xCurrent": fmt(xr), "gamescopeXCurrent": fmt(xr_gs)}));
}

fn statvfs(p: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs fills a caller-owned struct.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let f = s.f_frsize as u64;
    Some((s.f_blocks as u64 * f / (1 << 20), s.f_bavail as u64 * f / (1 << 20)))
}

pub(crate) fn storage(c: &mut Ctx<'_>) {
    let st = statvfs(&c.env.p(&c.env.home));
    c.f.s.home_free_mib = st.map(|s| s.1);
    c.f.data.insert("storage".into(), json!({"homeTotalMiB": st.map(|s| s.0), "homeFreeMiB": st.map(|s| s.1)}));
}

/// Phase H reads (SPEC §10.1 kit v0 list): logind, `id`, xe, platform-profile handlers,
/// `intel_pstate`, SMT, the SoC slider, `oxp_ec`, power-profiles-daemon's properties, the Hw1
/// provider, thermald/tuned/intel_lpmd.
pub(crate) fn phase_h(c: &mut Ctx<'_>) {
    let env = c.env;
    // logind
    let logind = c.bus.logind(env.uid);
    let logind_v = logind.as_ref().map(|l| {
        let sess = |s: &Option<bathys_system::logind::SessionInfo>| {
            s.as_ref().map(|s| {
                json!({"isThisUser": s.uid == env.uid, "uidIsRoot": s.uid == 0, "remote": s.remote, "class": s.class,
                       "state": s.state, "type": s.session_type, "active": s.active})
            })
        };
        json!({"present": l.present, "seat0Active": sess(&l.seat0_active), "userDisplay": sess(&l.user_display),
               "providerWouldAuthorize": l.provider_would_authorize})
    });
    c.f.s.logind_ok = logind.as_ref().filter(|l| l.present).map(|l| l.provider_would_authorize);
    if c.f.s.logind_ok.is_none() {
        let why = if !c.bus.available(BusKind::System) {
            "no-system-bus"
        } else if c.bus.name_has_owner(BusKind::System, bathys_system::logind::BUS_NAME) == Some(false) {
            "not-running"
        } else {
            "no-answer"
        };
        c.f.s.logind_unknown = Some(why.to_owned());
    }
    // id: uid and group names (group names come from packages, not from the person).
    let mut groups = Vec::new();
    if let Some(status) = fsx::read_small(&env.p("/proc/self/status"), 1 << 20) {
        if let Some(g) = status.lines().find_map(|l| l.strip_prefix("Groups:")) {
            for gid in g.split_whitespace().filter_map(|x| x.parse::<u32>().ok()) {
                groups.push(fsx::group_name(&env.p("/etc/group"), gid, &env.user));
            }
        }
    }
    // Platform-profile handlers.
    let mut handlers = Vec::new();
    for h in fsx::list_dir(&env.p("/sys/class/platform-profile")) {
        let b = format!("/sys/class/platform-profile/{h}");
        handlers.push(json!({"handler": h, "name": first_line(&env.p(format!("{b}/name"))), "profile": fact_g(c, &format!("{b}/profile"), true),
                             "choices": first_line(&env.p(format!("{b}/choices")))}));
    }
    let slider = "/sys/module/processor_thermal_soc_slider/parameters";
    let oxp_ec = env.p("/sys/module/oxp_ec").is_dir()
        || env.p("/sys/module/oxpec").is_dir()
        || c.f.s.hwmon_names.iter().any(|n| n == "oxp_ec" || n == "oxpec");
    // power-profiles-daemon: introspection and properties (read only).
    let mut ppd = Value::Null;
    for name in ["org.freedesktop.UPower.PowerProfiles", "net.hadess.PowerProfiles"] {
        if c.bus.name_has_owner(BusKind::System, name) != Some(true) {
            continue;
        }
        let path = format!("/{}", name.replace('.', "/"));
        let xml = c.bus.introspect(BusKind::System, name, &path).unwrap_or_default();
        let ifaces: Vec<String> = parse_introspection(&xml)
            .into_iter()
            .map(|i| i.name)
            .filter(|n| !n.starts_with("org.freedesktop.DBus."))
            .collect();
        let props = c.bus.get_all(BusKind::System, name, &path, name).unwrap_or_default();
        ppd = json!({"busName": name, "interfaces": ifaces, "properties": props});
        break;
    }
    // Hw1 provider.
    let hw1 = c.bus.hw1().unwrap_or_default();
    c.f.s.hw1_present = hw1.present;
    let hw1_v = json!({
        "present": hw1.present, "apiVersion": hw1.api_version, "providerName": hw1.provider_name, "providerVersion": hw1.provider_version,
        "deviceId": hw1.device_id, "knobs": hw1.knobs, "unavailable": hw1.unavailable, "problems": hw1.problems,
        "remotes": hw1.remotes.iter().map(|r| serde_json::to_value(r).unwrap_or(Value::Null)).collect::<Vec<_>>(),
        "state": hw1.state(|_, _| false).map(|s| serde_json::to_value(s).unwrap_or(Value::Null)),
    });
    let units: serde_json::Map<String, Value> = [
        "thermald.service",
        "tuned.service",
        "tuned-ppd.service",
        "intel_lpmd.service",
        "power-profiles-daemon.service",
    ]
    .iter()
    .map(|u| ((*u).to_owned(), json!(unit_active(&c.f.s, "system", u))))
    .collect();
    c.f.data.insert(
        "phaseH".into(),
        json!({
            "logind": logind_v, "id": {"uid": env.uid, "groups": groups},
            "platformProfiles": handlers,
            "intelPstate": {"status": fact_g(c, "/sys/devices/system/cpu/intel_pstate/status", true),
                            "eppChoices": fact_g(c, "/sys/devices/system/cpu/cpufreq/policy0/energy_performance_available_preferences", true)},
            "smtControl": fact_g(c, "/sys/devices/system/cpu/smt/control", true),
            "socSlider": {"balance": fact_g(c, &format!("{slider}/slider_balance"), true), "offset": fact_g(c, &format!("{slider}/slider_offset"), true)},
            "oxpEc": oxp_ec,
            "powerProfilesDaemon": ppd,
            "hw1": hw1_v,
            "units": units
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes() {
        assert_eq!(parse_mode("800x1280"), Some((800, 1280)));
        assert_eq!(parse_mode("1920x1200i"), Some((1920, 1200)));
        assert_eq!(parse_mode("x"), None);
        assert_eq!(x_root_size("localhost:10.0"), None, "never a TCP display");
    }
}
