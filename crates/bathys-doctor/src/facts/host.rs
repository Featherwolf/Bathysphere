// SPDX-License-Identifier: GPL-2.0-or-later
//! Device, OS, sandbox building blocks, systemd units, processes and the session mode.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use super::{Ctx, Summary};
use crate::env::LandlockAnswer;
use crate::fsx::{self, first_line, read_small, safe_token};

const T: Duration = Duration::from_secs(8);

/// Process names counted from `/proc/<pid>/comm` (counts only; nothing else is kept).
#[derive(Debug, Clone, Default)]
pub(crate) struct Procs {
    pub counts: BTreeMap<&'static str, u64>,
    pub webhelper_pids: Vec<u32>,
    pub steam_start_ticks: Option<u64>,
    pub steam_uptime: Option<u64>,
    pub scanned: bool,
}

impl Procs {
    pub fn n(&self, k: &str) -> u64 {
        self.counts.get(k).copied().unwrap_or(0)
    }
}

fn opt(v: &Option<String>) -> Value {
    v.clone().map(Value::String).unwrap_or(Value::Null)
}

pub(crate) fn device(c: &mut Ctx<'_>) {
    let dd = c.env.p("/sys/class/dmi/id");
    let mut dmi = serde_json::Map::new();
    // Never product_serial, board_serial, chassis_serial, product_uuid or chassis_asset_tag.
    for k in [
        "sys_vendor",
        "product_name",
        "product_family",
        "product_version",
        "board_vendor",
        "board_name",
        "bios_version",
    ] {
        dmi.insert(k.into(), opt(&first_line(&dd.join(k))));
    }
    let s = &mut c.f.s;
    s.dmi_vendor = first_line(&dd.join("sys_vendor")).or_else(|| first_line(&dd.join("board_vendor")));
    s.dmi_board = first_line(&dd.join("board_name"));
    s.dmi_product = first_line(&dd.join("product_name")).or_else(|| s.dmi_board.clone());
    let v = s.dmi_vendor.clone().unwrap_or_default();
    let p = s.dmi_product.clone().unwrap_or_default();
    s.device = match (v.as_str(), p.as_str()) {
        ("Valve", "Jupiter") => "Steam Deck LCD".into(),
        ("Valve", "Galileo") => "Steam Deck OLED".into(),
        ("ONE-NETBOOK", p) if p.starts_with("ONEXPLAYER 3") => "ONEXPLAYER 3".into(),
        (v, p) if v.starts_with("ASUSTeK") && p.contains("ROG Ally X") => "ASUS ROG Ally X".into(),
        (v, p) if v.starts_with("ASUSTeK") && p.contains("ROG Ally") => "ASUS ROG Ally".into(),
        ("", "") => "unknown device".into(),
        (v, p) => format!("{v} {p}").trim().to_owned(),
    };
    let (mut vendor, mut model, mut threads) = (None, None, 0u64);
    if let Some(ci) = read_small(&c.env.p("/proc/cpuinfo"), 4 << 20) {
        for l in ci.lines() {
            let (k, val) = l.split_once(':').map(|(a, b)| (a.trim(), b.trim())).unwrap_or((l.trim(), ""));
            match k {
                "vendor_id" if vendor.is_none() => vendor = Some(val.to_owned()),
                "model name" if model.is_none() => model = Some(val.to_owned()),
                "processor" => threads += 1,
                _ => {}
            }
        }
    }
    let mut gpus = Vec::new();
    for card in fsx::list_dir(&c.env.p("/sys/class/drm")) {
        if !card.starts_with("card") || card.contains('-') {
            continue;
        }
        let d = c.env.p("/sys/class/drm").join(&card);
        let vid = first_line(&d.join("device/vendor"));
        let driver = std::fs::read_link(d.join("device/driver"))
            .ok()
            .and_then(|t| t.file_name().map(|n| n.to_string_lossy().into_owned()));
        let vname = match vid.as_deref() {
            Some("0x1002") => Some("AMD"),
            Some("0x8086") => Some("Intel"),
            Some("0x10de") => Some("NVIDIA"),
            _ => None,
        };
        gpus.push(json!({"card": card, "vendorId": vid, "vendor": vname, "deviceId": first_line(&d.join("device/device")), "driver": driver}));
    }
    let mem = read_small(&c.env.p("/proc/meminfo"), 1 << 20).and_then(|m| {
        m.lines()
            .find(|l| l.starts_with("MemTotal:"))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|n| n.parse::<u64>().ok())
            .map(|kb| kb / 1024)
    });
    c.f.data.insert(
        "device".into(),
        json!({"dmi": dmi, "model": c.f.s.device, "cpu": {"vendor": vendor, "model": model, "threads": threads}, "gpus": gpus, "memoryMiB": mem}),
    );
}

pub(crate) fn os(c: &mut Ctx<'_>) {
    let mut f = c.env.p("/etc/os-release");
    if !f.is_file() {
        f = c.env.p("/usr/lib/os-release");
    }
    let mut kv: BTreeMap<String, String> = BTreeMap::new();
    if let Some(t) = read_small(&f, 1 << 20) {
        for l in t.lines() {
            let Some((k, v)) = l.split_once('=') else { continue };
            let v = v.trim();
            let v = v
                .strip_prefix('"')
                .and_then(|x| x.strip_suffix('"'))
                .or_else(|| v.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')))
                .unwrap_or(v);
            kv.insert(k.trim().to_owned(), v.to_owned());
        }
    }
    let g = |k: &str| kv.get(k).cloned().filter(|v| !v.is_empty());
    let id = g("ID");
    let (family, label, channel, src, handheld) = match id.as_deref() {
        Some("steamos") => {
            let ch = first_line(&c.env.p("/var/lib/steamos-branch")).and_then(|v| safe_token(&v));
            let src = ch.as_ref().map(|_| "/var/lib/steamos-branch".to_owned());
            let label = format!(
                "SteamOS {} (variant {}, build {})",
                g("VERSION_ID").unwrap_or("?".into()),
                g("VARIANT_ID").unwrap_or("?".into()),
                g("BUILD_ID").unwrap_or("?".into())
            );
            ("steamos", label, ch, src, false)
        }
        Some("cachyos") => {
            let hh = c.env.p("/usr/share/cachyos-handheld").is_dir() || pkgver(c, "cachyos-handheld").is_some();
            let label = if hh { "CachyOS Handheld Edition" } else { "CachyOS" }.to_owned();
            ("cachyos", label, Some("rolling".to_owned()), Some("CachyOS is a rolling release".to_owned()), hh)
        }
        Some("bazzite") => {
            let tag = read_small(&c.env.p("/usr/share/ublue-os/image-info.json"), 1 << 20)
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .and_then(|v| v["image-tag"].as_str().and_then(safe_token));
            let src = tag.as_ref().map(|_| "/usr/share/ublue-os/image-info.json".to_owned());
            let label = format!(
                "Bazzite {} ({})",
                g("VERSION_ID").unwrap_or("?".into()),
                g("VARIANT_ID").unwrap_or("?".into())
            );
            ("bazzite", label, tag, src, false)
        }
        _ => ("other", g("PRETTY_NAME").or_else(|| g("NAME")).unwrap_or_else(|| "unknown".into()), None, None, false),
    };
    let mut kernel = first_line(&c.env.p("/proc/sys/kernel/osrelease"));
    if kernel.is_none() && c.env.is_real() {
        // SAFETY: uname fills a caller-owned struct.
        let mut u: libc::utsname = unsafe { std::mem::zeroed() };
        if unsafe { libc::uname(&mut u) } == 0 {
            let r = unsafe { std::ffi::CStr::from_ptr(u.release.as_ptr()) };
            kernel = Some(r.to_string_lossy().into_owned());
        }
    }
    let mm = kernel.as_deref().and_then(|k| {
        let num: String = k.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        let mut it = num.split('.');
        Some(format!("{}.{}", it.next().filter(|s| !s.is_empty())?, it.next().filter(|s| !s.is_empty())?))
    });
    let s = &mut c.f.s;
    s.os_id = id.clone();
    s.os_version_id = g("VERSION_ID");
    s.os_build_id = g("BUILD_ID");
    s.os_variant_id = g("VARIANT_ID");
    s.os_label = label.clone();
    s.kernel = kernel.clone();
    c.f.data.insert(
        "os".into(),
        json!({
            "id": id, "idLike": g("ID_LIKE"), "name": g("NAME"), "versionId": g("VERSION_ID"), "versionCodename": g("VERSION_CODENAME"),
            "buildId": g("BUILD_ID"), "variantId": g("VARIANT_ID"), "variant": g("VARIANT"), "imageId": g("IMAGE_ID"),
            "imageVersion": g("IMAGE_VERSION"), "family": family, "cachyosHandheld": handheld, "label": label,
            "channel": {"value": channel, "source": src}, "kernel": kernel, "kernelMajorMinor": mm
        }),
    );
}

fn first_msg(o: &crate::env::Output) -> Option<String> {
    let t = if o.stderr.trim().is_empty() { &o.stdout } else { &o.stderr };
    t.lines().next().map(|l| l.chars().take(120).collect())
}

fn test_run(c: &Ctx<'_>, argv: &[&str]) -> (String, Option<String>) {
    if !c.env.runner.have(argv[0]) {
        return ("not-run".into(), None);
    }
    match c.env.runner.run(argv, T) {
        Some(o) if o.ok() => ("ok".into(), None),
        Some(o) if o.timed_out => ("failed".into(), Some("timed out".into())),
        Some(o) => ("failed".into(), first_msg(&o)),
        None => ("not-run".into(), None),
    }
}

pub(crate) fn sandbox(c: &mut Ctx<'_>) {
    let env = c.env;
    let lsm_line = first_line(&env.p("/sys/kernel/security/lsm"));
    let lsm: Vec<String> = lsm_line
        .as_deref()
        .map(|l| l.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    let in_list = lsm_line.as_ref().map(|_| lsm.iter().any(|l| l == "landlock"));
    let (abi, status) = match env.landlock {
        LandlockAnswer::Abi(a) => (Some(a), "available"),
        LandlockAnswer::Errno(38) => (None, "not-built"),
        LandlockAnswer::Errno(95) => (None, "disabled"),
        LandlockAnswer::Errno(_) => (None, "error"),
        LandlockAnswer::Unknown => (None, "unknown"),
    };
    let aa = first_line(&env.p("/sys/module/apparmor/parameters/enabled"));
    let aa_restrict = first_line(&env.p("/proc/sys/kernel/apparmor_restrict_unprivileged_userns"))
        .and_then(|v| v.parse::<i64>().ok());
    let selinux = env.p("/sys/fs/selinux/enforce").exists();
    let selinux_enforce = first_line(&env.p("/sys/fs/selinux/enforce")).and_then(|v| v.parse::<i64>().ok());
    let yama = first_line(&env.p("/proc/sys/kernel/yama/ptrace_scope")).and_then(|v| v.parse::<i64>().ok());
    let uns_max = first_line(&env.p("/proc/sys/user/max_user_namespaces")).and_then(|v| v.parse::<i64>().ok());
    let uns_clone =
        first_line(&env.p("/proc/sys/kernel/unprivileged_userns_clone")).and_then(|v| v.parse::<i64>().ok());
    let unshare = test_run(c, &["unshare", "-Ur", "true"]);
    let bw_user = test_run(c, &["bwrap", "--unshare-user", "--ro-bind", "/", "/", "true"]);
    let bw_all = test_run(
        c,
        &[
            "bwrap",
            "--unshare-all",
            "--die-with-parent",
            "--ro-bind",
            "/",
            "/",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "true",
        ],
    );
    // seccomp
    let (mut sc_field, mut sc_filters, mut nnp) = (None, None, None);
    if let Some(st) = read_small(&env.p("/proc/self/status"), 1 << 20) {
        for l in st.lines() {
            let Some((k, v)) = l.split_once(':') else { continue };
            let v = v.trim().parse::<i64>().ok();
            match k {
                "Seccomp" => sc_field = v,
                "Seccomp_filters" => sc_filters = v,
                "NoNewPrivs" => nnp = v,
                _ => {}
            }
        }
    }
    let actions = first_line(&env.p("/proc/sys/kernel/seccomp/actions_avail")).unwrap_or_default();
    let seccomp_ok = if !actions.is_empty() || sc_filters.is_some() { "yes" } else { "unknown" };
    // bubblewrap
    let bwrap_path =
        ["/usr/bin/bwrap", "/usr/local/bin/bwrap", "/bin/bwrap"].iter().map(|p| env.p(p)).find(|p| p.is_file());
    let have_bwrap = env.runner.have("bwrap");
    let (bw_mode, bw_setuid) = match bwrap_path.as_ref().and_then(|p| fsx::perm(p, env.uid)) {
        Some(p) => (Some(p.mode.clone()), Some(p.mode.as_bytes()[0] >= b'4')),
        None => (None, None),
    };
    let bw_version = if have_bwrap {
        env.runner
            .run(&["bwrap", "--version"], Duration::from_secs(5))
            .filter(|o| o.ok())
            .and_then(|o| o.stdout.lines().next().map(str::to_owned))
    } else {
        None
    };
    let bw_pkg = pkgver(c, "bubblewrap");
    // cgroups
    let v2 = env.p("/sys/fs/cgroup/cgroup.controllers").is_file();
    let ctl = first_line(
        &env.p(format!("/sys/fs/cgroup/user.slice/user-{0}.slice/user@{0}.service/cgroup.controllers", env.uid)),
    );
    let controllers: Vec<String> =
        ctl.as_deref().map(|l| l.split_whitespace().map(str::to_owned).collect()).unwrap_or_default();
    let ll = match status {
        "available" => "yes",
        "unknown" => "unknown",
        _ => "no",
    };
    let ns = match bw_all.0.as_str() {
        "ok" => "yes",
        "failed" => "no",
        _ => "unknown",
    };
    let sandbox = if ll == "no" {
        "none"
    } else if ll == "yes" && seccomp_ok == "yes" {
        if ns == "yes" {
            "full"
        } else {
            "reduced"
        }
    } else {
        "unknown"
    };
    let s = &mut c.f.s;
    s.landlock_abi = abi;
    s.landlock_status = status.into();
    s.lsm = lsm.clone();
    s.sandbox = sandbox.into();
    s.bwrap_all = bw_all.0.clone();
    s.unshare = unshare.0.clone();
    s.seccomp = seccomp_ok.into();
    s.cgroup_v2 = v2;
    s.cgroup_controllers = controllers.clone();
    let landlock_method = if env.is_real() { "syscall" } else { "fixture" };
    c.f.data.insert(
        "sandbox".into(),
        json!({
            "lsm": {"active": lsm, "landlockInList": in_list},
            "landlock": {"abi": abi, "status": status, "method": landlock_method},
            "apparmor": {"enabled": aa.as_deref().map(|v| v == "Y"), "restrictUnprivilegedUserns": aa_restrict},
            "selinux": {"present": selinux, "enforce": selinux_enforce},
            "yamaPtraceScope": yama,
            "userns": {
                "maxUserNamespaces": uns_max, "unprivilegedUsernsClone": uns_clone,
                "unshareTest": {"command": "unshare -Ur true", "result": unshare.0, "message": unshare.1},
                "bwrapTest": {"command": "bwrap --unshare-user --ro-bind / / true", "result": bw_user.0, "message": bw_user.1},
                "bwrapAllTest": {"command": "bwrap --unshare-all --die-with-parent --ro-bind / / --proc /proc --dev /dev true", "result": bw_all.0, "message": bw_all.1}
            },
            "seccomp": {"available": seccomp_ok == "yes", "modeOfThisProcess": sc_field, "actionsAvailable": actions.split_whitespace().collect::<Vec<_>>(), "noNewPrivs": nnp},
            "bubblewrap": {"present": have_bwrap || bwrap_path.is_some(), "path": bwrap_path.as_ref().map(|p| env.logical(p).to_string_lossy().into_owned()), "version": bw_version, "mode": bw_mode, "setuid": bw_setuid, "packageVersion": bw_pkg},
            "cgroup": {"v2": v2, "userManagerControllers": controllers},
            "summary": sandbox
        }),
    );
}

/// `systemctl show` output: blank-line separated blocks of `Key=Value`.
fn parse_show(text: &str) -> Vec<(String, String, String, String, String)> {
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let mut m: BTreeMap<&str, &str> = BTreeMap::new();
        for l in block.lines() {
            if let Some((k, v)) = l.split_once('=') {
                m.insert(k, v);
            }
        }
        if let Some(id) = m.get("Id") {
            let g = |k| m.get(k).copied().unwrap_or("").to_owned();
            out.push(((*id).to_owned(), g("LoadState"), g("ActiveState"), g("SubState"), g("UnitFileState")));
        }
    }
    out
}

pub(crate) const USER_UNITS: &[&str] = &[
    "graphical-session.target",
    "gamescope-session.target",
    "gamescope-session.service",
    "steam-launcher.service",
    "steamos-manager.service",
    "steamos-powerbuttond.service",
    "gamescope-mangoapp.service",
    "plugin_loader.service",
    "bathysphere-hostd.service",
];
pub(crate) const SYSTEM_UNITS: &[&str] = &[
    "steamos-manager.service",
    "inputplumber.service",
    "powerstation.service",
    "power-profiles-daemon.service",
    "tuned-ppd.service",
    "tuned.service",
    "hhd.service",
    "plugin_loader.service",
    "thermald.service",
    "intel_lpmd.service",
];

pub(crate) fn systemd(c: &mut Ctx<'_>) {
    let env = c.env;
    let have = env.runner.have("systemctl");
    let state = if have {
        env.runner
            .run(&["systemctl", "--user", "is-system-running"], Duration::from_secs(5))
            .and_then(|o| o.stdout.lines().next().and_then(safe_token))
            .unwrap_or_else(|| "unavailable".into())
    } else {
        "no-systemctl".into()
    };
    let mut units = Vec::new();
    for (scope, list) in [("user", USER_UNITS), ("system", SYSTEM_UNITS)] {
        if !have {
            break;
        }
        let mut argv = vec![
            "systemctl",
            if scope == "user" { "--user" } else { "--system" },
            "--no-pager",
            "show",
            "-p",
            "Id,LoadState,ActiveState,SubState,UnitFileState",
            "--",
        ];
        argv.extend_from_slice(list);
        if let Some(o) = env.runner.run(&argv, T) {
            for u in parse_show(&o.stdout) {
                units.push((scope.to_owned(), u));
            }
        }
    }
    // hhd runs as a template unit named after the user (hhd@<user>.service).
    let mut hhd = Vec::new();
    if have {
        if let Some(o) = env.runner.run(
            &["systemctl", "--system", "--no-pager", "list-units", "--all", "--plain", "--no-legend", "hhd@*"],
            Duration::from_secs(5),
        ) {
            for l in o.stdout.lines() {
                let f: Vec<&str> = l.split_whitespace().collect();
                let Some(u) = f.first().filter(|u| u.starts_with("hhd@") && u.ends_with(".service")) else { continue };
                let inst = &u[4..u.len() - 8];
                let name = if inst == env.user { "hhd@<user>.service" } else { "hhd@<other>.service" };
                hhd.push(format!("{name} {}", f.get(2).copied().unwrap_or("")));
                units.push((
                    "system".into(),
                    (
                        name.into(),
                        f.get(1).copied().unwrap_or("").into(),
                        f.get(2).copied().unwrap_or("").into(),
                        f.get(3).copied().unwrap_or("").into(),
                        String::new(),
                    ),
                ));
            }
        }
    }
    let rt_set = env.runtime_dir.is_some();
    let rt_exists = env.runtime_dir.as_ref().is_some_and(|d| env.p(d).is_dir());
    let session_bus = c.bus.available(crate::bus::BusKind::Session);
    let mut list = Vec::new();
    for (scope, (id, load, active, sub, file)) in &units {
        let nz = |s: &String| if s.is_empty() { Value::Null } else { Value::String(s.clone()) };
        list.push(json!({"scope": scope, "unit": id, "load": nz(load), "active": nz(active), "sub": nz(sub), "unitFileState": nz(file)}));
        c.f.s.units.insert(format!("{scope}:{id}"), (load.clone(), active.clone(), sub.clone(), file.clone()));
    }
    c.f.s.systemd_user = state.clone();
    c.f.data.insert("systemd".into(), json!({"userManager": state, "xdgRuntimeDirSet": rt_set, "xdgRuntimeDirExists": rt_exists, "sessionBus": session_bus, "units": list, "hhdInstances": hhd}));
}

/// `(load, active)` of a unit.
pub(crate) fn unit_active(s: &Summary, scope: &str, unit: &str) -> Option<String> {
    s.units.get(&format!("{scope}:{unit}")).map(|u| u.1.clone()).filter(|a| !a.is_empty())
}

fn scan_processes(c: &mut Ctx<'_>) {
    if c.procs.scanned {
        return;
    }
    let proc = c.env.p("/proc");
    let mut p = Procs { scanned: true, ..Default::default() };
    for name in fsx::list_dir(&proc) {
        let Ok(pid) = name.parse::<u32>() else { continue };
        let Some(comm) = read_small(&proc.join(&name).join("comm"), 4096) else { continue };
        let key: Option<&'static str> = match comm.trim_end() {
            "gamescope" | "gamescope-wl" => Some("gamescope"),
            "steam" => {
                if let Some(st) = read_small(&proc.join(&name).join("stat"), 64 * 1024) {
                    if let Some(rest) = st.rsplit_once(") ").map(|x| x.1) {
                        // Field 22 (starttime) is the 20th after "(comm) ".
                        if let Some(t) = rest.split_whitespace().nth(19).and_then(|v| v.parse::<u64>().ok()) {
                            p.steam_start_ticks = Some(p.steam_start_ticks.map_or(t, |o: u64| o.min(t)));
                        }
                    }
                }
                Some("steam")
            }
            "steamwebhelper" => {
                p.webhelper_pids.push(pid);
                Some("steamwebhelper")
            }
            "plasmashell" => Some("plasmashell"),
            "kwin_wayland" | "kwin_x11" => Some("kwin"),
            "gnome-shell" => Some("gnomeShell"),
            "mangoapp" => Some("mangoapp"),
            "PluginLoader" => Some("deckyPluginLoader"),
            "hhd" => Some("hhd"),
            "inputplumber" => Some("inputplumber"),
            "steamos-manager" => Some("steamosManager"),
            "powerstation" => Some("powerstation"),
            "polkit-kde-auth" | "polkit-gnome-au" | "lxpolkit" | "polkit-mate-aut" | "hyprpolkitagent" => {
                Some("polkitAgent")
            }
            _ => None,
        };
        if let Some(k) = key {
            *p.counts.entry(k).or_default() += 1;
        }
    }
    if let Some(start) = p.steam_start_ticks {
        let up = read_small(&c.env.p("/proc/uptime"), 4096)
            .and_then(|u| u.split(['.', ' ']).next().and_then(|n| n.parse::<u64>().ok()));
        if let Some(up) = up {
            p.steam_uptime = Some(up.saturating_sub(start / c.env.clk_tck.max(1)));
        }
    }
    c.procs = p;
}

pub(crate) fn session(c: &mut Ctx<'_>) {
    scan_processes(c);
    let p = &c.procs;
    let target = unit_active(&c.f.s, "user", "gamescope-session.target").as_deref() == Some("active");
    let mut ev = Vec::new();
    if target {
        ev.push("gamescope-session.target is active".to_owned());
    }
    if p.n("gamescope") > 0 {
        ev.push(format!("{} gamescope process(es) running", p.n("gamescope")));
    }
    if p.n("plasmashell") > 0 {
        ev.push("plasmashell (KDE desktop) running".into());
    }
    if p.n("kwin") > 0 {
        ev.push("kwin (KDE window manager) running".into());
    }
    if p.n("gnomeShell") > 0 {
        ev.push("gnome-shell running".into());
    }
    let desktop = p.n("plasmashell") + p.n("kwin") + p.n("gnomeShell") > 0;
    let mode = if target || (p.n("gamescope") > 0 && !desktop) {
        "game"
    } else if desktop {
        "desktop"
    } else {
        "unknown"
    };
    let over_ssh = c.env.var("SSH_CONNECTION").is_some() || c.env.var("SSH_TTY").is_some();
    let tok = |k| c.env.var(k).and_then(safe_token);
    let counts: serde_json::Map<String, Value> = [
        "gamescope",
        "steam",
        "steamwebhelper",
        "plasmashell",
        "kwin",
        "gnomeShell",
        "mangoapp",
        "deckyPluginLoader",
        "hhd",
        "inputplumber",
        "steamosManager",
        "powerstation",
        "polkitAgent",
    ]
    .iter()
    .map(|k| ((*k).to_owned(), Value::from(p.n(k))))
    .collect();
    c.f.s.mode = mode.into();
    c.f.s.over_ssh = over_ssh;
    c.f.s.steam_running = p.n("steam") > 0;
    c.f.s.steam_uptime = p.steam_uptime;
    c.f.data.insert(
        "session".into(),
        json!({"mode": mode, "evidence": ev, "xdgCurrentDesktop": tok("XDG_CURRENT_DESKTOP"), "xdgSessionType": tok("XDG_SESSION_TYPE"),
               "desktopSession": tok("DESKTOP_SESSION"), "overSsh": over_ssh, "processes": counts}),
    );
}

/// Package databases (pacman's `local/` dirs, SteamOS's read-only one first).
pub(crate) fn pkg_dbs(env: &crate::env::Env) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut cands: Vec<String> = Vec::new();
    if let Some(conf) = read_small(&env.p("/etc/pacman.conf"), 1 << 20) {
        for l in conf.lines() {
            let l = l.trim();
            if let Some(v) = l.strip_prefix("DBPath") {
                if let Some(v) = v.trim().strip_prefix('=') {
                    cands.push(v.split_whitespace().next().unwrap_or("").to_owned());
                }
            }
        }
    }
    cands.push("/usr/lib/holo/pacmandb".into());
    cands.push("/var/lib/pacman".into());
    for c in cands {
        if c.is_empty() {
            continue;
        }
        let d = env.p(c.trim_end_matches('/')).join("local");
        if d.is_dir() && !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

/// Installed version of a package: pacman's database, else `rpm -q` against a system rpm
/// database, else `dpkg-query`.
pub(crate) fn pkgver(c: &Ctx<'_>, name: &str) -> Option<String> {
    for db in &c.pkg_dbs {
        for entry in fsx::list_dir(db) {
            if !entry.starts_with(&format!("{name}-")) {
                continue;
            }
            let Some(desc) = read_small(&db.join(&entry).join("desc"), 1 << 20) else { continue };
            let mut lines = desc.lines();
            let (mut n, mut v) = (None, None);
            while let Some(l) = lines.next() {
                match l {
                    "%NAME%" => n = lines.next().map(str::to_owned),
                    "%VERSION%" => v = lines.next().map(str::to_owned),
                    _ => {}
                }
            }
            if n.as_deref() == Some(name) {
                return v;
            }
        }
    }
    let ok = |s: &str| !s.is_empty() && !s.contains(' ') && !s.contains('$') && !s.contains('\n');
    // Only a system rpm database, named with --dbpath: Debian's rpm defaults to ~/.rpmdb and
    // creates it on the first query, and the doctor writes nothing outside its report.
    let rpm_db = ["/usr/lib/sysimage/rpm", "/var/lib/rpm"]
        .into_iter()
        .map(|d| c.env.p(d))
        .find(|d| ["rpmdb.sqlite", "Packages", "Packages.db"].iter().any(|f| d.join(f).is_file()));
    if let (Some(db), true) = (rpm_db, c.env.runner.have("rpm")) {
        let db = db.to_string_lossy();
        if let Some(o) = c
            .env
            .runner
            .run(&["rpm", "-q", "--qf", "%{VERSION}-%{RELEASE}", name, "--dbpath", &db], Duration::from_secs(5))
        {
            if o.ok() && ok(o.stdout.trim()) {
                return Some(o.stdout.trim().to_owned());
            }
        }
    }
    if c.env.runner.have("dpkg-query") {
        if let Some(o) = c.env.runner.run(&["dpkg-query", "-W", "-f=${Version}", name], Duration::from_secs(5)) {
            if o.ok() && ok(o.stdout.trim()) {
                return Some(o.stdout.trim().to_owned());
            }
        }
    }
    None
}

/// The device profile (kit v0's `pick_profile`).
pub(crate) fn pick_profile(s: &mut Summary) {
    let p = s.dmi_product.as_deref().unwrap_or("");
    s.profile = match s.os_id.as_deref() {
        Some("steamos") if p == "Jupiter" || p == "Galileo" => "deck-stock",
        Some("steamos") => "steamos-other",
        Some("cachyos") if s.dmi_vendor.as_deref() == Some("ONE-NETBOOK") && p == "ONEXPLAYER 3" => "cachyos-oxp3",
        Some("cachyos") => "cachyos-other",
        Some("bazzite") => "bazzite",
        _ => "other",
    }
    .into();
}

/// The steamwebhelper flags that matter for the threat model (nothing else of the command line).
pub(crate) fn webhelper_flags(root: &Path, pids: &[u32]) -> Vec<String> {
    let mut out = std::collections::BTreeSet::new();
    for pid in pids {
        let Some(b) = fsx::read_bytes(&root.join(pid.to_string()).join("cmdline"), 1 << 20) else { continue };
        for a in b.split(|x| *x == 0).map(|a| String::from_utf8_lossy(a).into_owned()) {
            let keep = match a.as_str() {
                "--no-sandbox"
                | "--site-per-process"
                | "--disable-site-isolation-trials"
                | "--disable-gpu-sandbox"
                | "--in-process-gpu" => Some(a.clone()),
                x if x.starts_with("--type=")
                    && x[7..].bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
                    && x.len() > 7 =>
                {
                    Some(a.clone())
                }
                x if x.starts_with("--remote-debugging-port=")
                    && x[24..].bytes().all(|b| b.is_ascii_digit())
                    && x.len() > 24 =>
                {
                    Some(a.clone())
                }
                x if x.starts_with("--remote-debugging-address=") => {
                    let addr = &x[27..];
                    let w = match addr {
                        "127.0.0.1" | "::1" | "localhost" => "loopback",
                        "0.0.0.0" | "::" => "any",
                        _ => "other",
                    };
                    Some(format!("--remote-debugging-address={w}"))
                }
                x if x.starts_with("--enable-features=") => Some("--enable-features".into()),
                x if x.starts_with("--disable-features=") => Some("--disable-features".into()),
                _ => None,
            };
            if let Some(k) = keep {
                out.insert(k);
            }
        }
    }
    out.into_iter().collect()
}

pub(crate) fn scan(c: &mut Ctx<'_>) {
    scan_processes(c);
}
