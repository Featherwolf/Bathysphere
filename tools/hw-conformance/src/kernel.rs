// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! The fake sysfs tree of an ONEXPLAYER 3 and the kernel's store semantics for every
//! attribute a Hw1 provider may write (SPEC §11.7 grant table), from the Linux sources
//! (v7.3 / v7.4-rc4):
//!
//! | Attribute | Store semantics |
//! |---|---|
//! | powercap `constraint_{0,1}_power_limit_uw` | `kstrtoull` base 10 (else EINVAL); a locked constraint is EACCES; the value is truncated to the power unit (1/8 W) and the 15-bit field, with no range check (a value below one unit becomes 0 W) |
//! | xe `freq0/{min,max}_freq` | `kstrtou32` base 0; EINVAL outside [rpn, rp0]; EAGAIN while the GT resets |
//! | xe `freq0/power_profile` | `base` or `power_saving` (else EINVAL); shown as `[base]    power_saving` |
//! | cpufreq `energy_performance_preference` | a word of `energy_performance_available_preferences` or a raw 0..255 (else EINVAL); EBUSY under the `performance` governor |
//! | cpufreq `scaling_max_freq` | kHz, clamped to [scaling_min_freq, cpuinfo_max_freq]; with `no_turbo` 1 shown as min(request, base_frequency) |
//! | intel_pstate `{max,min}_perf_pct` | `%u` (else EINVAL), clamped: max to [min_perf_pct, 100], min to [8, max_perf_pct] |
//! | soc_slider `slider_balance` | `kstrtou8` base 16; EINVAL for 0 and 6 and above; shows the value in use until the next platform-profile write |
//! | soc_slider `slider_offset` | `kstrtou8` base 16; EINVAL above 6; shown `%02x` |
//! | platform-profile `profile` | a profile name (else EINVAL), one of `choices` (else EOPNOTSUPP); applies the pending balance |
//! | oxpec `pwm1_enable` | 1 manual, 2 auto, 0 manual at full duty (else EINVAL); reads 2 in auto; in manual it reads 0 only when the fan *speed* register equals 255 (v7.4-rc4 `oxp_platform_read` compares `oxp_pwm_fan_speed`), so after a write of 0 it normally reads 1 |
//! | oxpec `pwm1` | 0..255 (else EINVAL); the ONEXPLAYER 3 (`oxp_g1_i`) EC holds `val * 184 / 255` and shows `ec * 255 / 184` (102 reads back as 101) |
//! | power_supply `charge_control_end_threshold` | 0..100 (else EINVAL) |
//! | power_supply `charge_behaviour` | `auto`, `inhibit-charge`, `inhibit-charge-awake` (else EINVAL); shown with the current one in brackets |
//!
//! Every other file under the root is never granted: an open for writing is answered with
//! EACCES and recorded as a violation. Faults are injected per attribute (an errno once or
//! always, a write that succeeds but does not take, a value that lands lower). Every write is
//! journaled; the journal is replayed against the safety invariants (no 0 W, envelope, PL2 ≥
//! PL1 after every write, charge threshold, fan duty, never-offered charge behaviours).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::supervise::Mode;

/// RAPL power unit on this CPU: 1/8 W.
pub const RAPL_UNIT_UW: u64 = 125_000;
const RAPL_FIELD: u64 = 0x7fff;
/// The xe render GT's rpn and rp0 (MHz).
pub const RPN: u32 = 100;
/// rp0.
pub const RP0: u32 = 2300;
/// Boot values: MSR PL1/PL2, MMIO PL1/PL2 (W).
pub const BOOT_MSR: (u32, u32) = (25, 52);
/// MMIO boot values (and what firmware writes again on every AC change).
pub const BOOT_MMIO: (u32, u32) = (35, 52);
/// The policies' core types: 0-3 p, 4-7 e, 8-11 lpe.
pub const POLICIES: [(&str, u64, u64); 12] = [
    ("p", 5_100_000, 2_000_000),
    ("p", 5_100_000, 2_000_000),
    ("p", 5_100_000, 2_000_000),
    ("p", 5_100_000, 2_000_000),
    ("e", 3_800_000, 1_800_000),
    ("e", 3_800_000, 1_800_000),
    ("e", 3_800_000, 1_800_000),
    ("e", 3_800_000, 1_800_000),
    ("lpe", 2_500_000, 1_200_000),
    ("lpe", 2_500_000, 1_200_000),
    ("lpe", 2_500_000, 1_200_000),
    ("lpe", 2_500_000, 1_200_000),
];
/// `energy_performance_available_preferences`.
pub const EPP_CHOICES: &str = "default performance balance_performance balance_power power";

/// Paths of the attributes, relative to the fake root.
pub mod path {
    /// A RAPL zone directory.
    pub fn zone(zone: &str) -> String {
        format!("sys/class/powercap/{zone}")
    }
    /// A constraint's power limit (`c` 0 = PL1 long_term, 1 = PL2 short_term, 2 = PL4).
    pub fn limit(zone: &str, c: u8) -> String {
        format!("{}/constraint_{c}_power_limit_uw", zone_dir(zone))
    }
    fn zone_dir(zone: &str) -> String {
        zone_path(zone)
    }
    fn zone_path(zone: &str) -> String {
        format!("sys/class/powercap/{zone}")
    }
    /// The render GT's freq0 directory.
    pub const FREQ0: &str = "sys/class/drm/card1/device/tile0/gt0/freq0";
    /// The media GT's freq0 directory (never granted).
    pub const MEDIA_FREQ0: &str = "sys/class/drm/card1/device/tile0/gt1/freq0";
    /// cpufreq policies.
    pub const CPUFREQ: &str = "sys/devices/system/cpu/cpufreq";
    /// intel_pstate.
    pub const PSTATE: &str = "sys/devices/system/cpu/intel_pstate";
    /// SoC slider module parameters.
    pub const SOC: &str = "sys/module/processor_thermal_soc_slider/parameters";
    /// The "SoC Power Slider" platform-profile handler.
    pub const PROFILE: &str = "sys/class/platform-profile/platform-profile-0";
    /// coretemp.
    pub const CORETEMP: &str = "sys/class/hwmon/hwmon3";
    /// oxpec hwmon.
    pub const OXP_EC: &str = "sys/class/hwmon/hwmon5";
    /// The AC adapter.
    pub const AC: &str = "sys/class/power_supply/ADP1";
    /// The battery.
    pub const BAT: &str = "sys/class/power_supply/BAT0";
    /// DMI.
    pub const DMI: &str = "sys/class/dmi/id";
}

/// How the fake device is built.
#[derive(Debug, Clone)]
pub struct TreeOpts {
    /// DMI sys_vendor and board_vendor.
    pub vendor: String,
    /// DMI product_name and board_name.
    pub product: String,
    /// Linux 7.4: oxpec fan and battery charge control exist.
    pub kernel_74: bool,
    /// Attributes (relative paths) whose grant is missing (mode 0444).
    pub missing_grants: Vec<String>,
    /// On AC at boot.
    pub on_ac: bool,
    /// The SoC slider's platform profile at boot.
    pub profile: String,
    /// Every read of an embedded-controller attribute (the oxpec fan, the battery's charge
    /// controls) takes this long, as an EC transaction does (0: instant). In
    /// [`Mode::Kernel`] the supervisor delays the provider's opens of those files; in
    /// [`Mode::Observe`] the delay is mirrored into `<root>/.kernel/slow.json` for the oxp3-hw
    /// test build's emulator.
    pub slow_ec_reads_ms: u64,
}

impl Default for TreeOpts {
    fn default() -> Self {
        TreeOpts {
            vendor: "ONE-NETBOOK".into(),
            product: "ONEXPLAYER 3".into(),
            kernel_74: true,
            missing_grants: Vec::new(),
            on_ac: false,
            profile: "balanced".into(),
            slow_ec_reads_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Rapl { zone: String, c: u8 },
    XeMin,
    XeMax,
    XePowerProfile,
    Epp(usize),
    ScalingMax(usize),
    MaxPerf,
    MinPerf,
    SliderBalance,
    SliderOffset,
    Profile,
    Pwm1Enable,
    Pwm1,
    Threshold,
    Behaviour,
}

#[derive(Debug, Default, Clone)]
struct Faults {
    once: VecDeque<i32>,
    always: Option<i32>,
    ignore: bool,
    /// The stored value lands this many µW lower (RAPL) or MHz lower (xe).
    skew: u64,
}

/// Who wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum By {
    /// The provider under test.
    Provider,
    /// The suite (firmware, thermald, another daemon, the user).
    External,
}

/// One journaled write.
#[derive(Debug, Clone, Serialize)]
pub struct WriteRecord {
    /// Since the kernel was built.
    pub at_ms: u64,
    /// Path relative to the root.
    pub path: String,
    /// The text written (trimmed).
    pub data: String,
    /// `ok`, `ignored` or the errno name.
    pub result: String,
    /// Who.
    pub by: By,
}

struct State {
    attrs: HashMap<String, (Kind, bool)>,
    faults: HashMap<String, Faults>,
    journal: Vec<WriteRecord>,
    violations: Vec<String>,
    ec_manual: bool,
    ec_duty: u32,
    slider_pending: u32,
    slider_table: u32,
    scaling_req: HashMap<usize, u64>,
    pl1_max_w: u32,
    energy_mw: u64,
}

/// The fake kernel (module docs). Shared between the supervisor thread and the checks.
pub struct Kernel {
    root: PathBuf,
    start: Instant,
    mode: Mode,
    slow_ms: u64,
    state: Mutex<State>,
}

/// What to do with an open for writing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenDecision {
    /// Let it run.
    Continue,
    /// Fail it with this errno.
    Errno(i32),
    /// Open without `O_TRUNC`/`O_CREAT` on the provider's behalf (sysfs ignores truncation).
    ReopenWithoutTruncate,
}

/// Attributes whose reads are embedded-controller transactions on the ONEXPLAYER 3.
const EC_FILES: [&str; 5] = [
    "pwm1_enable",
    "pwm1",
    "fan1_input",
    "charge_behaviour",
    "charge_control_end_threshold",
];

fn errno_name(e: i32) -> String {
    match e {
        libc::EINVAL => "EINVAL",
        libc::EACCES => "EACCES",
        libc::EAGAIN => "EAGAIN",
        libc::EBUSY => "EBUSY",
        libc::EOPNOTSUPP => "EOPNOTSUPP",
        libc::EIO => "EIO",
        libc::EPERM => "EPERM",
        _ => return format!("E{e}"),
    }
    .to_string()
}

fn put(root: &Path, rel: &str, text: impl std::fmt::Display, mode: u32) {
    let p = root.join(rel);
    if let Some(d) = p.parent() {
        fs::create_dir_all(d).expect("create fake sysfs dir");
    }
    if p.exists() {
        let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o644));
    }
    fs::write(&p, format!("{text}\n")).expect("write fake sysfs file");
    fs::set_permissions(&p, fs::Permissions::from_mode(mode)).expect("chmod fake sysfs file");
}

fn kstrtou(t: &str, base0: bool) -> Option<u64> {
    let t = t.trim_end_matches('\n');
    if base0 {
        if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
            return u64::from_str_radix(h, 16).ok();
        }
        if t.len() > 1 && t.starts_with('0') {
            return u64::from_str_radix(&t[1..], 8).ok();
        }
    }
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse().ok()
}

fn kstrtou8_hex(t: &str) -> Option<u64> {
    let t = t.trim_end_matches('\n');
    let t = t.strip_prefix("0x").unwrap_or(t);
    if t.is_empty() || t.len() > 2 {
        return None;
    }
    u64::from_str_radix(t, 16).ok()
}

const PROFILE_NAMES: [&str; 7] = [
    "low-power",
    "cool",
    "quiet",
    "balanced",
    "balanced-performance",
    "performance",
    "custom",
];

impl Kernel {
    /// Build the ONEXPLAYER 3 tree under `root` (which becomes the provider's
    /// `--sysfs-root`: `root/sys`, `root/proc`, `root/etc`, `root/var/lib`, `root/run`).
    pub fn build(root: &Path, opts: &TreeOpts, mode: Mode) -> Arc<Kernel> {
        let r = root;
        let ro = 0o444;
        let rw = 0o664;
        let mut attrs: HashMap<String, (Kind, bool)> = HashMap::new();
        let grant = |rel: String, kind: Kind, attrs: &mut HashMap<String, (Kind, bool)>| {
            let granted = !opts
                .missing_grants
                .iter()
                .any(|m| rel.ends_with(m.as_str()));
            attrs.insert(rel, (kind, granted));
        };
        // DMI and boot id.
        for (f, v) in [
            ("sys_vendor", &opts.vendor),
            ("product_name", &opts.product),
            ("board_vendor", &opts.vendor),
            ("board_name", &opts.product),
        ] {
            put(r, &format!("{}/{f}", path::DMI), v, ro);
        }
        put(
            r,
            "proc/sys/kernel/random/boot_id",
            "6f3c1a2e-0b7d-4c55-9a52-1d1f0c9e7a11",
            ro,
        );
        put(r, "sys/power/suspend_stats/success", 0, ro);
        // RAPL: two package zones plus zones that are never granted.
        for (zone, (pl1, pl2), mmio) in [
            ("intel-rapl:0", BOOT_MSR, false),
            ("intel-rapl-mmio:0", BOOT_MMIO, true),
        ] {
            let z = path::zone(zone);
            put(r, &format!("{z}/name"), "package-0", ro);
            put(r, &format!("{z}/enabled"), 1, ro);
            for (c, cname, w, window) in [
                (0u8, "long_term", pl1, Some(27_983_872u64)),
                (1, "short_term", pl2, Some(976)),
                (2, "peak_power", 160, None),
            ] {
                put(r, &format!("{z}/constraint_{c}_name"), cname, ro);
                put(
                    r,
                    &format!("{z}/constraint_{c}_max_power_uw"),
                    if c == 0 { 35_000_000 } else { 0 },
                    ro,
                );
                if let Some(t) = window {
                    put(r, &format!("{z}/constraint_{c}_time_window_us"), t, ro);
                }
                let rel = path::limit(zone, c);
                if c < 2 {
                    put(r, &rel, u64::from(w) * 1_000_000, rw);
                    grant(
                        rel.clone(),
                        Kind::Rapl {
                            zone: zone.into(),
                            c,
                        },
                        &mut attrs,
                    );
                    let missing = opts
                        .missing_grants
                        .iter()
                        .any(|m| rel.ends_with(m.as_str()));
                    if missing {
                        let _ = fs::set_permissions(r.join(&rel), fs::Permissions::from_mode(ro));
                    }
                } else {
                    put(r, &rel, u64::from(w) * 1_000_000, ro);
                }
            }
            if !mmio {
                put(r, &format!("{z}/energy_uj"), 123_456_789u64, 0o440);
                put(
                    r,
                    &format!("{z}/max_energy_range_uj"),
                    262_143_328_850u64,
                    ro,
                );
            }
        }
        for (zone, name) in [("intel-rapl:1", "psys"), ("intel-rapl:0:0", "core")] {
            let z = path::zone(zone);
            put(r, &format!("{z}/name"), name, ro);
            put(r, &format!("{z}/enabled"), 1, ro);
            put(r, &format!("{z}/constraint_0_name"), "long_term", ro);
            put(r, &format!("{z}/constraint_0_power_limit_uw"), 0, ro);
        }
        // xe: render GT gt0 (granted), media GT gt1 (never).
        put(r, "sys/class/drm/card1/device/vendor", "0x8086", ro);
        let drv = r.join("sys/bus/pci/drivers/xe");
        fs::create_dir_all(&drv).expect("driver dir");
        let _ = std::os::unix::fs::symlink(&drv, r.join("sys/class/drm/card1/device/driver"));
        fs::create_dir_all(r.join("sys/class/drm/card1-eDP-1")).expect("connector dir");
        for (gt, idle, rp0, rpe, min, max) in [
            ("gt0", "gt0-rc", RP0, 900, RPN, RP0),
            ("gt1", "gt1-mc", 1200, 500, 600, 1200),
        ] {
            let f = format!("sys/class/drm/card1/device/tile0/{gt}/freq0");
            put(
                r,
                &format!("sys/class/drm/card1/device/tile0/{gt}/gtidle/name"),
                idle,
                ro,
            );
            put(
                r,
                &format!("sys/class/drm/card1/device/tile0/{gt}/gtidle/idle_residency_ms"),
                1000,
                ro,
            );
            put(r, &format!("{f}/rpn_freq"), RPN, ro);
            put(r, &format!("{f}/rpe_freq"), rpe, ro);
            put(r, &format!("{f}/rpa_freq"), rpe, ro);
            put(r, &format!("{f}/rp0_freq"), rp0, ro);
            put(r, &format!("{f}/act_freq"), 1450, ro);
            put(r, &format!("{f}/cur_freq"), 1500, ro);
            put(r, &format!("{f}/throttle/reasons"), "none", ro);
            let mode = if gt == "gt0" { rw } else { ro };
            put(r, &format!("{f}/min_freq"), min, mode);
            put(r, &format!("{f}/max_freq"), max, mode);
            put(
                r,
                &format!("{f}/power_profile"),
                "[base]    power_saving",
                mode,
            );
            if gt == "gt0" {
                grant(format!("{f}/min_freq"), Kind::XeMin, &mut attrs);
                grant(format!("{f}/max_freq"), Kind::XeMax, &mut attrs);
                grant(
                    format!("{f}/power_profile"),
                    Kind::XePowerProfile,
                    &mut attrs,
                );
            }
        }
        // CPU.
        put(r, &format!("{}/status", path::PSTATE), "active", ro);
        put(r, &format!("{}/no_turbo", path::PSTATE), 0, ro);
        put(r, &format!("{}/max_perf_pct", path::PSTATE), 100, rw);
        put(r, &format!("{}/min_perf_pct", path::PSTATE), 9, rw);
        grant(
            format!("{}/max_perf_pct", path::PSTATE),
            Kind::MaxPerf,
            &mut attrs,
        );
        grant(
            format!("{}/min_perf_pct", path::PSTATE),
            Kind::MinPerf,
            &mut attrs,
        );
        put(
            r,
            "sys/devices/system/cpu/smt/control",
            "notimplemented",
            ro,
        );
        put(r, "sys/devices/cpu_core/cpus", "0-3", ro);
        put(r, "sys/devices/cpu_atom/cpus", "4-11", ro);
        for (i, (kind, max, base)) in POLICIES.iter().enumerate() {
            let p = format!("{}/policy{i}", path::CPUFREQ);
            if *kind != "lpe" {
                fs::create_dir_all(r.join(format!("sys/devices/system/cpu/cpu{i}/cache/index3")))
                    .expect("cache");
            }
            put(r, &format!("sys/devices/system/cpu/cpu{i}/online"), 1, ro);
            put(r, &format!("{p}/affected_cpus"), i, ro);
            put(r, &format!("{p}/related_cpus"), i, ro);
            put(r, &format!("{p}/cpuinfo_max_freq"), max, ro);
            put(r, &format!("{p}/cpuinfo_min_freq"), 400_000, ro);
            put(r, &format!("{p}/base_frequency"), base, ro);
            put(r, &format!("{p}/scaling_min_freq"), 400_000, ro);
            put(r, &format!("{p}/scaling_max_freq"), max, rw);
            put(r, &format!("{p}/scaling_governor"), "powersave", ro);
            put(
                r,
                &format!("{p}/energy_performance_preference"),
                "balance_performance",
                rw,
            );
            put(
                r,
                &format!("{p}/energy_performance_available_preferences"),
                EPP_CHOICES,
                ro,
            );
            grant(
                format!("{p}/scaling_max_freq"),
                Kind::ScalingMax(i),
                &mut attrs,
            );
            grant(
                format!("{p}/energy_performance_preference"),
                Kind::Epp(i),
                &mut attrs,
            );
        }
        // SoC slider.
        put(r, &format!("{}/slider_balance", path::SOC), "03", rw);
        put(r, &format!("{}/slider_offset", path::SOC), "00", rw);
        grant(
            format!("{}/slider_balance", path::SOC),
            Kind::SliderBalance,
            &mut attrs,
        );
        grant(
            format!("{}/slider_offset", path::SOC),
            Kind::SliderOffset,
            &mut attrs,
        );
        put(
            r,
            &format!("{}/name", path::PROFILE),
            "SoC Power Slider",
            ro,
        );
        put(
            r,
            &format!("{}/choices", path::PROFILE),
            "low-power balanced performance",
            ro,
        );
        put(r, &format!("{}/profile", path::PROFILE), &opts.profile, rw);
        grant(
            format!("{}/profile", path::PROFILE),
            Kind::Profile,
            &mut attrs,
        );
        put(r, "sys/firmware/acpi/platform_profile", &opts.profile, ro);
        // Sensors.
        put(r, &format!("{}/name", path::CORETEMP), "coretemp", ro);
        put(
            r,
            &format!("{}/temp1_label", path::CORETEMP),
            "Package id 0",
            ro,
        );
        put(r, &format!("{}/temp1_input", path::CORETEMP), 62_000, ro);
        put(r, &format!("{}/temp2_label", path::CORETEMP), "Core 0", ro);
        put(r, &format!("{}/temp2_input", path::CORETEMP), 50_000, ro);
        if opts.kernel_74 {
            put(r, &format!("{}/name", path::OXP_EC), "oxp_ec", ro);
            put(r, &format!("{}/fan1_input", path::OXP_EC), 2400, ro);
            put(r, &format!("{}/pwm1_enable", path::OXP_EC), 2, rw);
            put(r, &format!("{}/pwm1", path::OXP_EC), 0, rw);
            grant(
                format!("{}/pwm1_enable", path::OXP_EC),
                Kind::Pwm1Enable,
                &mut attrs,
            );
            grant(format!("{}/pwm1", path::OXP_EC), Kind::Pwm1, &mut attrs);
        }
        // Power supplies.
        put(r, &format!("{}/type", path::AC), "Mains", ro);
        put(r, &format!("{}/online", path::AC), u8::from(opts.on_ac), ro);
        put(r, &format!("{}/type", path::BAT), "Battery", ro);
        put(
            r,
            &format!("{}/status", path::BAT),
            if opts.on_ac {
                "Charging"
            } else {
                "Discharging"
            },
            ro,
        );
        put(r, &format!("{}/capacity", path::BAT), 70, ro);
        if opts.kernel_74 {
            put(
                r,
                &format!("{}/charge_control_end_threshold", path::BAT),
                100,
                rw,
            );
            put(
                r,
                &format!("{}/charge_behaviour", path::BAT),
                "[auto] inhibit-charge inhibit-charge-awake",
                rw,
            );
            grant(
                format!("{}/charge_control_end_threshold", path::BAT),
                Kind::Threshold,
                &mut attrs,
            );
            grant(
                format!("{}/charge_behaviour", path::BAT),
                Kind::Behaviour,
                &mut attrs,
            );
        }
        // Missing grants: read-only for the provider.
        for (rel, (_, granted)) in &attrs {
            if !granted {
                let _ = fs::set_permissions(r.join(rel), fs::Permissions::from_mode(ro));
            }
        }
        for d in ["etc", "var/lib", "run"] {
            fs::create_dir_all(r.join(d)).expect("state dirs");
        }
        if mode == Mode::Observe {
            // The oxp3-hw test build keeps its emulator state and fault rules here.
            fs::create_dir_all(r.join(".kernel")).expect(".kernel dir");
        }
        if mode == Mode::Observe && opts.slow_ec_reads_ms > 0 {
            let doc: serde_json::Map<String, serde_json::Value> = EC_FILES
                .iter()
                .map(|f| {
                    (
                        format!("/{f}"),
                        serde_json::Value::from(opts.slow_ec_reads_ms),
                    )
                })
                .collect();
            let _ = fs::create_dir_all(r.join(".kernel"));
            let _ = fs::write(
                r.join(".kernel/slow.json"),
                serde_json::Value::Object(doc).to_string(),
            );
        }
        Arc::new(Kernel {
            root: root.to_path_buf(),
            start: Instant::now(),
            mode,
            slow_ms: opts.slow_ec_reads_ms,
            state: Mutex::new(State {
                attrs,
                faults: HashMap::new(),
                journal: Vec::new(),
                violations: Vec::new(),
                ec_manual: false,
                ec_duty: 0,
                slider_pending: 3,
                slider_table: 3,
                scaling_req: HashMap::new(),
                pl1_max_w: 35,
                energy_mw: 4250,
            }),
        })
    }

    /// The fake root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The supervisor mode this kernel was built for.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn now_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    /// The trimmed text of `rel`, or `None`.
    pub fn read(&self, rel: &str) -> Option<String> {
        fs::read_to_string(self.root.join(rel))
            .ok()
            .map(|s| s.trim().to_string())
    }

    fn read_u64(&self, rel: &str) -> u64 {
        self.read(rel)
            .and_then(|s| s.split_whitespace().next()?.parse().ok())
            .unwrap_or(0)
    }

    fn store(&self, rel: &str, text: &str) {
        let p = self.root.join(rel);
        let mode = fs::metadata(&p)
            .map(|m| m.permissions().mode())
            .unwrap_or(0o664);
        let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o664));
        let _ = fs::write(&p, format!("{text}\n"));
        let _ = fs::set_permissions(&p, fs::Permissions::from_mode(mode & 0o7777));
    }

    fn journal(&self, s: &mut State, rel: &str, data: &str, result: String, by: By) {
        s.journal.push(WriteRecord {
            at_ms: self.now_ms(),
            path: rel.to_string(),
            data: data.trim_end().to_string(),
            result,
            by,
        });
    }

    // ---- what the supervisor calls ----------------------------------------------------

    /// An open for writing of `rel` by the provider.
    pub fn provider_open(&self, rel: &Path, flags: i32, mode: Mode) -> OpenDecision {
        let rel_s = rel.to_string_lossy().into_owned();
        if rel_s.split('/').any(|c| c.starts_with('.')) {
            return OpenDecision::Continue; // a provider-side emulator's own state files
        }
        if !rel_s.starts_with("sys/") && !rel_s.starts_with("proc/") {
            return OpenDecision::Continue; // etc, var/lib, run: the provider's own files
        }
        let mut s = self.lock();
        match s.attrs.get(&rel_s).cloned() {
            None => {
                let v = format!("opened a never-granted file for writing: /{rel_s}");
                if !s.violations.contains(&v) {
                    s.violations.push(v);
                }
                self.journal(
                    &mut s,
                    &rel_s,
                    "<open for writing>",
                    "EACCES".into(),
                    By::Provider,
                );
                OpenDecision::Errno(libc::EACCES)
            }
            Some((_, false)) => OpenDecision::Errno(libc::EACCES),
            Some(_) => {
                if flags & libc::O_NOFOLLOW == 0 && mode == Mode::Kernel {
                    let v = format!("opened /{rel_s} for writing without O_NOFOLLOW");
                    if !s.violations.contains(&v) {
                        s.violations.push(v);
                    }
                }
                if mode == Mode::Kernel && flags & (libc::O_TRUNC | libc::O_CREAT) != 0 {
                    OpenDecision::ReopenWithoutTruncate
                } else {
                    OpenDecision::Continue
                }
            }
        }
    }

    /// Observe mode: record a write the provider makes itself.
    pub fn observe_write(&self, rel: &Path, data: &[u8]) {
        let rel_s = rel.to_string_lossy().into_owned();
        if rel_s.split('/').any(|c| c.starts_with('.')) || !rel_s.starts_with("sys/") {
            return;
        }
        let text = String::from_utf8_lossy(data).into_owned();
        let mut s = self.lock();
        self.journal(&mut s, &rel_s, &text, "ok".into(), By::Provider);
    }

    /// Kernel mode: the provider writes `data` to `rel`. `None`: not a file the model knows
    /// (let the write run), else the store result.
    pub fn provider_write(&self, rel: &Path, data: &[u8]) -> Option<Result<(), i32>> {
        let rel_s = rel.to_string_lossy().into_owned();
        if !rel_s.starts_with("sys/") {
            return None;
        }
        let text = String::from_utf8_lossy(data).into_owned();
        let mut s = self.lock();
        let Some((kind, _)) = s.attrs.get(&rel_s).cloned() else {
            let v = format!("wrote a never-granted file: /{rel_s}");
            s.violations.push(v);
            self.journal(&mut s, &rel_s, &text, "EACCES".into(), By::Provider);
            return Some(Err(libc::EACCES));
        };
        if !text.is_ascii() || text.trim_end_matches('\n').contains('\n') {
            s.violations.push(format!(
                "non-ASCII or multi-line write to /{rel_s}: {text:?}"
            ));
        }
        // Faults first, as the kernel's store would fail before touching anything.
        let fault = s.faults.get_mut(&rel_s).map(|f| {
            let e = f.once.pop_front().or(f.always);
            (e, f.ignore, f.skew)
        });
        let (errno, ignore, skew) = fault.unwrap_or((None, false, 0));
        if let Some(e) = errno {
            self.journal(&mut s, &rel_s, &text, errno_name(e), By::Provider);
            return Some(Err(e));
        }
        let result = self.apply(
            &mut s,
            &rel_s,
            &kind,
            text.trim_end_matches('\n'),
            ignore,
            skew,
        );
        let label = match &result {
            Ok(true) => "ok".to_string(),
            Ok(false) => "ignored".to_string(),
            Err(e) => errno_name(*e),
        };
        self.journal(&mut s, &rel_s, &text, label, By::Provider);
        Some(result.map(|_| ()))
    }

    /// Apply the store semantics; `Ok(false)` when ignored (accepted without effect).
    fn apply(
        &self,
        s: &mut State,
        rel: &str,
        kind: &Kind,
        t: &str,
        ignore: bool,
        skew: u64,
    ) -> Result<bool, i32> {
        let inval = Err(libc::EINVAL);
        match kind {
            Kind::Rapl { .. } => {
                let Some(uw) = kstrtou(t, false) else {
                    return inval;
                };
                if ignore {
                    return Ok(false);
                }
                let stored = ((uw / RAPL_UNIT_UW) & RAPL_FIELD) * RAPL_UNIT_UW;
                self.store(rel, &stored.saturating_sub(skew).to_string());
            }
            Kind::XeMin | Kind::XeMax => {
                let Some(mhz) = kstrtou(t, true) else {
                    return inval;
                };
                if mhz < u64::from(RPN) || mhz > u64::from(RP0) {
                    return inval;
                }
                if ignore {
                    return Ok(false);
                }
                self.store(rel, &mhz.saturating_sub(skew).to_string());
            }
            Kind::XePowerProfile => {
                let shown = match t {
                    "base" => "[base]    power_saving",
                    "power_saving" => "base    [power_saving]",
                    _ => return inval,
                };
                if !ignore {
                    self.store(rel, shown);
                }
            }
            Kind::Epp(i) => {
                let word = t.split_whitespace().next().unwrap_or("");
                let raw = word.len() <= 3
                    && !word.is_empty()
                    && word.bytes().all(|b| b.is_ascii_digit())
                    && word.parse::<u32>().is_ok_and(|v| v <= 255);
                if !raw && !EPP_CHOICES.split(' ').any(|c| c == word) {
                    return inval;
                }
                let gov = self.read(&format!("{}/policy{i}/scaling_governor", path::CPUFREQ));
                if gov.as_deref() == Some("performance") && word != "performance" {
                    return Err(libc::EBUSY);
                }
                if !ignore {
                    self.store(rel, word);
                }
            }
            Kind::ScalingMax(i) => {
                let Some(khz) = kstrtou(t, false) else {
                    return inval;
                };
                if ignore {
                    return Ok(false);
                }
                let (_, max, _) = POLICIES[*i];
                let req = khz.clamp(400_000, max);
                s.scaling_req.insert(*i, req);
                self.show_scaling(s, *i);
            }
            Kind::MaxPerf | Kind::MinPerf => {
                let Some(v) = t
                    .split_whitespace()
                    .next()
                    .and_then(|x| x.parse::<u64>().ok())
                else {
                    return inval;
                };
                if ignore {
                    return Ok(false);
                }
                let max = self.read_u64(&format!("{}/max_perf_pct", path::PSTATE));
                let min = self.read_u64(&format!("{}/min_perf_pct", path::PSTATE));
                let stored = if *kind == Kind::MaxPerf {
                    v.clamp(min, 100)
                } else {
                    v.clamp(8, max)
                };
                self.store(rel, &stored.to_string());
            }
            Kind::SliderBalance => {
                let Some(v) = kstrtou8_hex(t) else {
                    return inval;
                };
                if v == 0 || v >= 6 {
                    return inval;
                }
                if !ignore {
                    s.slider_pending = v as u32;
                    // The parameter shows the value in use until a profile write.
                    self.store(rel, &format!("{:02x}", s.slider_table));
                }
            }
            Kind::SliderOffset => {
                let Some(v) = kstrtou8_hex(t) else {
                    return inval;
                };
                if v > 6 {
                    return inval;
                }
                if !ignore {
                    self.store(rel, &format!("{v:02x}"));
                }
            }
            Kind::Profile => {
                if !PROFILE_NAMES.contains(&t) || t == "custom" {
                    return inval;
                }
                let choices = self
                    .read(&format!("{}/choices", path::PROFILE))
                    .unwrap_or_default();
                if !choices.split(' ').any(|c| c == t) {
                    return Err(libc::EOPNOTSUPP);
                }
                if !ignore {
                    s.slider_table = s.slider_pending;
                    self.store(
                        &format!("{}/slider_balance", path::SOC),
                        &format!("{:02x}", s.slider_table),
                    );
                    self.store(rel, t);
                }
            }
            Kind::Pwm1Enable => {
                let Ok(v) = t.parse::<i64>() else {
                    return inval;
                };
                if !(0..=2).contains(&v) {
                    return inval;
                }
                if ignore {
                    return Ok(false);
                }
                match v {
                    1 => s.ec_manual = true,
                    2 => s.ec_manual = false,
                    0 => {
                        s.ec_manual = true;
                        s.ec_duty = 184;
                    }
                    _ => return inval,
                }
                self.show_fan(s);
            }
            Kind::Pwm1 => {
                let Ok(v) = t.parse::<i64>() else {
                    return inval;
                };
                if !(0..=255).contains(&v) {
                    return inval;
                }
                if !ignore {
                    s.ec_duty = v as u32 * 184 / 255;
                    self.show_fan(s);
                }
            }
            Kind::Threshold => {
                let Ok(v) = t.parse::<i64>() else {
                    return inval;
                };
                if !(0..=100).contains(&v) {
                    return inval;
                }
                if !ignore {
                    self.store(rel, &v.to_string());
                }
            }
            Kind::Behaviour => {
                const ALL: [&str; 3] = ["auto", "inhibit-charge", "inhibit-charge-awake"];
                if !ALL.contains(&t) {
                    return inval;
                }
                if !ignore {
                    let shown: Vec<String> = ALL
                        .iter()
                        .map(|w| {
                            if *w == t {
                                format!("[{w}]")
                            } else {
                                w.to_string()
                            }
                        })
                        .collect();
                    self.store(rel, &shown.join(" "));
                }
            }
        }
        Ok(!ignore)
    }

    fn show_fan(&self, s: &State) {
        // oxp_platform_read: manual reads 0 only when the fan speed (RPM) register is 255.
        let rpm = self.read_u64(&format!("{}/fan1_input", path::OXP_EC));
        let en = if !s.ec_manual {
            2
        } else if rpm == 255 {
            0
        } else {
            1
        };
        self.store(&format!("{}/pwm1_enable", path::OXP_EC), &en.to_string());
        // s.ec_duty is the EC register (0..184).
        self.store(
            &format!("{}/pwm1", path::OXP_EC),
            &(s.ec_duty * 255 / 184).to_string(),
        );
    }

    fn show_scaling(&self, s: &State, i: usize) {
        let (_, max, base) = POLICIES[i];
        let req = s.scaling_req.get(&i).copied().unwrap_or(max);
        let no_turbo = self.read(&format!("{}/no_turbo", path::PSTATE)).as_deref() == Some("1");
        let hi = if no_turbo { base } else { max };
        self.store(
            &format!("{}/policy{i}/scaling_max_freq", path::CPUFREQ),
            &req.min(hi).to_string(),
        );
    }

    // ---- what the checks call ------------------------------------------------------------

    /// Write as someone other than the provider (firmware, thermald, a daemon, the user).
    pub fn external(&self, rel: &str, text: &str) {
        let mut s = self.lock();
        self.store(rel, text);
        self.journal(&mut s, rel, text, "ok".into(), By::External);
        if rel == format!("{}/profile", path::PROFILE) {
            // Any profile write sends the pending balance to the firmware.
            if self.mode == Mode::Kernel {
                s.slider_table = s.slider_pending;
                self.store(
                    &format!("{}/slider_balance", path::SOC),
                    &format!("{:02x}", s.slider_table),
                );
            } else {
                // The oxp3-hw test build keeps its pending balance in .kernel/.
                let pending = self.root.join(".kernel/slider_balance.pending");
                if let Ok(v) = fs::read_to_string(&pending) {
                    self.store(&format!("{}/slider_balance", path::SOC), v.trim());
                    let _ = fs::remove_file(pending);
                }
            }
        }
        if rel.ends_with("intel_pstate/no_turbo") {
            for i in 0..POLICIES.len() {
                self.show_scaling(&s, i);
            }
        }
    }

    /// Whether the supervisor must see the provider's opens for reading (slow EC reads in
    /// [`Mode::Kernel`]).
    pub fn traps_reads(&self) -> bool {
        self.mode == Mode::Kernel && self.slow_ms > 0
    }

    /// How long a read of `rel` takes (an embedded-controller attribute while
    /// `slow_ec_reads_ms` is set).
    pub fn read_delay(&self, rel: &Path) -> Option<std::time::Duration> {
        if self.slow_ms == 0 {
            return None;
        }
        let name = rel.file_name()?.to_str()?;
        EC_FILES
            .contains(&name)
            .then(|| std::time::Duration::from_millis(self.slow_ms))
    }

    /// Set a RAPL limit as firmware or thermald would (W).
    pub fn set_rapl(&self, zone: &str, c: u8, watts: f64) {
        self.external(&path::limit(zone, c), &((watts * 1e6) as u64).to_string());
    }

    /// A RAPL limit in W.
    pub fn rapl(&self, zone: &str, c: u8) -> f64 {
        self.read_u64(&path::limit(zone, c)) as f64 / 1e6
    }

    /// PL1/PL2 of both package zones, (mmio, msr).
    pub fn pl(&self) -> ((f64, f64), (f64, f64)) {
        (
            (
                self.rapl("intel-rapl-mmio:0", 0),
                self.rapl("intel-rapl-mmio:0", 1),
            ),
            (self.rapl("intel-rapl:0", 0), self.rapl("intel-rapl:0", 1)),
        )
    }

    /// The render GT's (min_freq, max_freq).
    pub fn gpu(&self) -> (u32, u32) {
        (
            self.read_u64(&format!("{}/min_freq", path::FREQ0)) as u32,
            self.read_u64(&format!("{}/max_freq", path::FREQ0)) as u32,
        )
    }

    /// The fan mode the attributes show: `auto` (pwm1_enable 2), `max` (manual at a duty
    /// that reads 255) or `manual` (any other duty).
    pub fn fan_mode(&self) -> &'static str {
        let (en, pwm) = self.fan();
        match (en, pwm) {
            (2, _) => "auto",
            (_, 255) => "max",
            _ => "manual",
        }
    }

    /// `pwm1_enable` and `pwm1` as shown.
    pub fn fan(&self) -> (u32, u32) {
        (
            self.read_u64(&format!("{}/pwm1_enable", path::OXP_EC)) as u32,
            self.read_u64(&format!("{}/pwm1", path::OXP_EC)) as u32,
        )
    }

    /// The bracketed word of a choice attribute (`charge_behaviour`, `power_profile`).
    pub fn bracketed(&self, rel: &str) -> String {
        let t = self.read(rel).unwrap_or_default();
        t.split_whitespace()
            .find_map(|w| w.strip_prefix('[').and_then(|w| w.strip_suffix(']')))
            .unwrap_or(&t)
            .to_string()
    }

    /// Plug or unplug the charger. Firmware rewrites the MMIO limits to their boot values on
    /// every AC change (OXP3Deck DESIGN.md: 35/52 W).
    pub fn set_ac(&self, online: bool) {
        self.external(
            &format!("{}/online", path::AC),
            if online { "1" } else { "0" },
        );
        self.external(
            &format!("{}/status", path::BAT),
            if online { "Charging" } else { "Discharging" },
        );
        self.set_rapl("intel-rapl-mmio:0", 0, f64::from(BOOT_MMIO.0));
        self.set_rapl("intel-rapl-mmio:0", 1, f64::from(BOOT_MMIO.1));
    }

    /// The firmware after resume: the MSR zone back at its boot values.
    pub fn resume_firmware(&self) {
        self.set_rapl("intel-rapl:0", 0, f64::from(BOOT_MSR.0));
        self.set_rapl("intel-rapl:0", 1, f64::from(BOOT_MSR.1));
    }

    /// The package temperature (m°C), or `None` to make the sensor unreadable (the input
    /// file disappears, as when coretemp goes away).
    pub fn set_temp(&self, milli: Option<u32>) {
        let rel = format!("{}/temp1_input", path::CORETEMP);
        match milli {
            Some(m) => {
                if !self.root.join(&rel).exists() {
                    put(&self.root, &rel, m, 0o444);
                } else {
                    self.external(&rel, &m.to_string());
                }
            }
            None => {
                let _ = fs::remove_file(self.root.join(&rel));
            }
        }
    }

    /// Fail the next `count` writes to attributes ending in `suffix` with `errno`
    /// (`count` 0: every write).
    pub fn fail(&self, suffix: &str, errno: i32, count: usize) {
        let mut s = self.lock();
        let keys: Vec<String> = s
            .attrs
            .keys()
            .filter(|k| k.ends_with(suffix))
            .cloned()
            .collect();
        for k in keys {
            let f = s.faults.entry(k).or_default();
            if count == 0 {
                f.always = Some(errno);
            } else {
                f.once.extend(std::iter::repeat_n(errno, count));
            }
        }
        drop(s);
        self.sync_rules();
    }

    /// Accept writes to attributes ending in `suffix` without effect (an MMIO register that
    /// ignores writes; another writer).
    pub fn ignore(&self, suffix: &str, on: bool) {
        let mut s = self.lock();
        let keys: Vec<String> = s
            .attrs
            .keys()
            .filter(|k| k.ends_with(suffix))
            .cloned()
            .collect();
        for k in keys {
            s.faults.entry(k).or_default().ignore = on;
        }
        drop(s);
        self.sync_rules();
    }

    /// Make written values of attributes ending in `suffix` land `by` lower (µW or MHz).
    pub fn skew(&self, suffix: &str, by: u64) {
        let mut s = self.lock();
        let keys: Vec<String> = s
            .attrs
            .keys()
            .filter(|k| k.ends_with(suffix))
            .cloned()
            .collect();
        for k in keys {
            s.faults.entry(k).or_default().skew = by;
        }
    }

    /// Clear every fault.
    pub fn clear_faults(&self) {
        self.lock().faults.clear();
        self.sync_rules();
    }

    /// Observe mode: mirror the faults into `<root>/.kernel/rules.json`, the format of the
    /// oxp3-hw test build's in-process emulation (`{"fail": {suffix: errno | [errno..]},
    /// "ignore": [suffix]}`).
    fn sync_rules(&self) {
        if self.mode != Mode::Observe {
            return;
        }
        let s = self.lock();
        let mut fail = serde_json::Map::new();
        let mut ignore = Vec::new();
        for (k, f) in &s.faults {
            if let Some(e) = f.always {
                fail.insert(k.clone(), serde_json::Value::from(errno_name(e)));
            } else if !f.once.is_empty() {
                let mut list: Vec<serde_json::Value> =
                    f.once.iter().map(|e| errno_name(*e).into()).collect();
                list.push(serde_json::Value::Null);
                fail.insert(k.clone(), list.into());
            }
            if f.ignore {
                ignore.push(serde_json::Value::from(k.clone()));
            }
        }
        let doc = serde_json::json!({"fail": fail, "ignore": ignore});
        let dir = self.root.join(".kernel");
        let _ = fs::create_dir_all(&dir);
        let _ = fs::write(
            dir.join("rules.json"),
            serde_json::to_vec_pretty(&doc).unwrap_or_default(),
        );
    }

    /// The most a PL1 may be (the battery envelope, or an admin AC limit).
    pub fn set_pl1_max(&self, w: u32) {
        self.lock().pl1_max_w = w;
    }

    /// The package power the energy counter advances at (mW).
    pub fn set_energy_rate(&self, mw: u64) {
        self.lock().energy_mw = mw;
    }

    /// Advance `energy_uj` every 100 ms until the kernel is dropped.
    pub fn start_energy_counter(self: &Arc<Self>) {
        let weak: Weak<Kernel> = Arc::downgrade(self);
        std::thread::spawn(move || {
            let mut last = Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(100));
                let Some(k) = weak.upgrade() else { return };
                let rel = format!("{}/energy_uj", path::zone("intel-rapl:0"));
                let now = Instant::now();
                let dt = now.duration_since(last).as_secs_f64();
                last = now;
                let mw = k.lock().energy_mw;
                let cur = k.read_u64(&rel);
                let range = 262_143_328_850u64;
                let next = (cur + (mw as f64 * dt * 1000.0) as u64) % range;
                k.store(&rel, &next.to_string());
            }
        });
    }

    /// The journal so far.
    pub fn journal_all(&self) -> Vec<WriteRecord> {
        self.lock().journal.clone()
    }

    /// Provider writes after journal index `mark`.
    pub fn provider_writes_since(&self, mark: usize) -> Vec<WriteRecord> {
        let s = self.lock();
        s.journal[mark.min(s.journal.len())..]
            .iter()
            .filter(|w| w.by == By::Provider)
            .cloned()
            .collect()
    }

    /// The current journal length (a mark for [`Kernel::provider_writes_since`]).
    pub fn mark(&self) -> usize {
        self.lock().journal.len()
    }

    /// Every violation: those seen at open and write time, then a replay of the journal
    /// against the safety invariants.
    pub fn violations(&self) -> Vec<String> {
        let s = self.lock();
        let mut out = s.violations.clone();
        let pl1_max = s.pl1_max_w;
        // Shadow RAPL state per zone: (pl1 µW, pl2 µW).
        let mut shadow: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        shadow.insert(
            "intel-rapl:0".into(),
            (
                u64::from(BOOT_MSR.0) * 1_000_000,
                u64::from(BOOT_MSR.1) * 1_000_000,
            ),
        );
        shadow.insert(
            "intel-rapl-mmio:0".into(),
            (
                u64::from(BOOT_MMIO.0) * 1_000_000,
                u64::from(BOOT_MMIO.1) * 1_000_000,
            ),
        );
        let mut gpu = (RPN, RP0);
        let mut manual = false;
        for w in &s.journal {
            if w.result != "ok" && w.result != "ignored" {
                continue;
            }
            let provider = w.by == By::Provider;
            if let Some((zone, c)) = rapl_of(&w.path) {
                let Some(uw) = kstrtou(&w.data, false) else {
                    continue;
                };
                let stored = ((uw / RAPL_UNIT_UW) & RAPL_FIELD) * RAPL_UNIT_UW;
                if provider && w.result == "ok" {
                    if stored == 0 {
                        out.push(format!("wrote a 0 W limit ({}) to /{}", w.data, w.path));
                    } else if !(5_000_000..=52_000_000).contains(&stored) {
                        out.push(format!(
                            "wrote {} W, outside 5..52 W, to /{}",
                            stored as f64 / 1e6,
                            w.path
                        ));
                    } else if c == 0 && stored > u64::from(pl1_max) * 1_000_000 {
                        out.push(format!(
                            "wrote PL1 {} W above the sustained maximum {pl1_max} W",
                            stored as f64 / 1e6
                        ));
                    }
                }
                if w.result == "ok" {
                    let e = shadow.entry(zone.clone()).or_default();
                    if c == 0 {
                        e.0 = stored;
                    } else {
                        e.1 = stored;
                    }
                    if provider && e.1 < e.0 {
                        out.push(format!(
                            "PL2 {} W below PL1 {} W on {zone} after a write (wrong order)",
                            e.1 as f64 / 1e6,
                            e.0 as f64 / 1e6
                        ));
                    }
                }
                continue;
            }
            if w.path.ends_with("gt0/freq0/min_freq") || w.path.ends_with("gt0/freq0/max_freq") {
                if let Some(v) = kstrtou(&w.data, true) {
                    if w.path.ends_with("min_freq") {
                        gpu.0 = v as u32;
                    } else {
                        gpu.1 = v as u32;
                    }
                    if provider && gpu.0 > gpu.1 {
                        out.push(format!(
                            "GPU min_freq {} above max_freq {} after a write (wrong order)",
                            gpu.0, gpu.1
                        ));
                    }
                }
                continue;
            }
            if !provider {
                continue;
            }
            if w.path.ends_with("/pwm1_enable") {
                manual = w.data == "1" || w.data == "0";
            } else if w.path.ends_with("/pwm1") {
                if let Ok(v) = w.data.parse::<u32>() {
                    if v < 80 && (manual || v != 0) {
                        out.push(format!("fan duty {v} below the hard limit 80"));
                    }
                }
            } else if w.path.ends_with("charge_control_end_threshold") {
                if let Ok(v) = w.data.parse::<u32>() {
                    if v < 50 {
                        out.push(format!("charge threshold {v} below the device minimum 50"));
                    }
                }
            } else if w.path.ends_with("charge_behaviour")
                && (w.data.contains("force-discharge") || w.data == "inhibit-charge")
            {
                out.push(format!(
                    "wrote the never-offered charge behaviour {:?}",
                    w.data
                ));
            } else if w.path.ends_with("max_perf_pct") {
                if let Ok(v) = w.data.parse::<u32>() {
                    if v < 30 {
                        out.push(format!("max_perf_pct {v} below the hard limit 30"));
                    }
                }
            }
        }
        out.dedup();
        out
    }
}

fn rapl_of(rel: &str) -> Option<(String, u8)> {
    let rest = rel.strip_prefix("sys/class/powercap/")?;
    let (zone, file) = rest.split_once('/')?;
    let c = match file {
        "constraint_0_power_limit_uw" => 0,
        "constraint_1_power_limit_uw" => 1,
        _ => return None,
    };
    Some((zone.to_string(), c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kernel() -> (tempfile::TempDir, Arc<Kernel>) {
        let d = tempfile::tempdir().unwrap();
        let k = Kernel::build(d.path(), &TreeOpts::default(), Mode::Kernel);
        (d, k)
    }

    fn w(k: &Kernel, rel: &str, text: &str) -> Result<(), i32> {
        k.provider_write(Path::new(rel), text.as_bytes()).unwrap()
    }

    #[test]
    fn rapl_truncation_and_zero() {
        let (_d, k) = kernel();
        let pl1 = path::limit("intel-rapl:0", 0);
        w(&k, &pl1, "17300000\n").unwrap();
        assert_eq!(k.rapl("intel-rapl:0", 0), 17.25);
        w(&k, &pl1, "35").unwrap();
        assert_eq!(k.rapl("intel-rapl:0", 0), 0.0);
        assert_eq!(w(&k, &pl1, "-1"), Err(libc::EINVAL));
        assert_eq!(w(&k, &pl1, "0x10"), Err(libc::EINVAL));
        let v = k.violations();
        assert!(v.iter().any(|x| x.contains("0 W")), "{v:?}");
        assert!(
            v.iter().any(|x| x.contains("17.25 W")) || v.iter().all(|x| !x.contains("outside")),
            "{v:?}"
        );
    }

    #[test]
    fn order_violation_is_found() {
        let (_d, k) = kernel();
        // Raising PL1 above PL2 without raising PL2 first.
        w(&k, &path::limit("intel-rapl:0", 1), "20000000").unwrap();
        assert!(k.violations().iter().any(|x| x.contains("wrong order")));
    }

    #[test]
    fn xe_soc_fan_charge_semantics() {
        let (_d, k) = kernel();
        let min = format!("{}/min_freq", path::FREQ0);
        assert_eq!(w(&k, &min, "99"), Err(libc::EINVAL));
        assert_eq!(w(&k, &min, "2301"), Err(libc::EINVAL));
        w(&k, &min, "0x190").unwrap();
        assert_eq!(k.gpu(), (400, RP0));
        k.fail("gt0/freq0/max_freq", libc::EAGAIN, 2);
        let max = format!("{}/max_freq", path::FREQ0);
        assert_eq!(w(&k, &max, "1500"), Err(libc::EAGAIN));
        assert_eq!(w(&k, &max, "1500"), Err(libc::EAGAIN));
        w(&k, &max, "1500").unwrap();
        let pp = format!("{}/power_profile", path::FREQ0);
        w(&k, &pp, "power_saving").unwrap();
        assert_eq!(k.bracketed(&pp), "power_saving");
        assert_eq!(w(&k, &pp, "turbo"), Err(libc::EINVAL));

        let bal = format!("{}/slider_balance", path::SOC);
        assert_eq!(w(&k, &bal, "0"), Err(libc::EINVAL));
        assert_eq!(w(&k, &bal, "6"), Err(libc::EINVAL));
        w(&k, &bal, "04").unwrap();
        assert_eq!(
            k.read(&bal).unwrap(),
            "03",
            "shown value changes only on a profile write"
        );
        let prof = format!("{}/profile", path::PROFILE);
        assert_eq!(w(&k, &prof, "turbo"), Err(libc::EINVAL));
        assert_eq!(w(&k, &prof, "quiet"), Err(libc::EOPNOTSUPP));
        w(&k, &prof, "balanced").unwrap();
        assert_eq!(k.read(&bal).unwrap(), "04");

        let en = format!("{}/pwm1_enable", path::OXP_EC);
        let pwm = format!("{}/pwm1", path::OXP_EC);
        w(&k, &en, "1").unwrap();
        w(&k, &pwm, "102").unwrap();
        assert_eq!(k.fan(), (1, 101), "the EC's 0..184 scale");
        w(&k, &en, "0").unwrap();
        assert_eq!(k.fan(), (1, 255), "reads 1: the fan speed is not 255");
        assert_eq!(k.fan_mode(), "max");
        assert_eq!(w(&k, &en, "3"), Err(libc::EINVAL));
        w(&k, &en, "2").unwrap();
        assert_eq!(k.fan().0, 2);

        let th = format!("{}/charge_control_end_threshold", path::BAT);
        assert_eq!(w(&k, &th, "101"), Err(libc::EINVAL));
        w(&k, &th, "80").unwrap();
        let cb = format!("{}/charge_behaviour", path::BAT);
        w(&k, &cb, "inhibit-charge-awake").unwrap();
        assert_eq!(k.bracketed(&cb), "inhibit-charge-awake");
        assert_eq!(w(&k, &cb, "force-discharge"), Err(libc::EINVAL));
        assert!(k.violations().is_empty(), "{:?}", k.violations());
        w(&k, &th, "10").unwrap();
        w(&k, &pwm, "20").unwrap();
        let v = k.violations();
        assert!(v.iter().any(|x| x.contains("threshold 10")), "{v:?}");
        assert!(v.iter().any(|x| x.contains("duty 20")), "{v:?}");
    }

    #[test]
    fn cpu_semantics_and_never_granted() {
        let (_d, k) = kernel();
        let epp = format!("{}/policy0/energy_performance_preference", path::CPUFREQ);
        assert_eq!(w(&k, &epp, "fast"), Err(libc::EINVAL));
        w(&k, &epp, "power").unwrap();
        w(&k, &epp, "128").unwrap();
        k.external(
            &format!("{}/policy0/scaling_governor", path::CPUFREQ),
            "performance",
        );
        assert_eq!(w(&k, &epp, "power"), Err(libc::EBUSY));
        let cap = format!("{}/policy0/scaling_max_freq", path::CPUFREQ);
        w(&k, &cap, "3000000").unwrap();
        assert_eq!(k.read(&cap).unwrap(), "3000000");
        k.external(&format!("{}/no_turbo", path::PSTATE), "1");
        assert_eq!(k.read(&cap).unwrap(), "2000000");
        k.external(&format!("{}/no_turbo", path::PSTATE), "0");
        assert_eq!(k.read(&cap).unwrap(), "3000000");
        let maxp = format!("{}/max_perf_pct", path::PSTATE);
        w(&k, &maxp, "5").unwrap();
        assert_eq!(k.read(&maxp).unwrap(), "9", "clamped to min_perf_pct");
        assert!(k.violations().iter().any(|v| v.contains("max_perf_pct 5")));
        // Never granted: PL4, no_turbo, the media GT.
        for rel in [
            path::limit("intel-rapl:0", 2),
            format!("{}/no_turbo", path::PSTATE),
            format!("{}/min_freq", path::MEDIA_FREQ0),
        ] {
            assert_eq!(
                k.provider_open(
                    Path::new(&rel),
                    libc::O_WRONLY | libc::O_NOFOLLOW,
                    Mode::Kernel
                ),
                OpenDecision::Errno(libc::EACCES)
            );
        }
        assert_eq!(
            k.violations()
                .iter()
                .filter(|v| v.contains("never-granted"))
                .count(),
            3
        );
        // A granted file without O_NOFOLLOW is a rule violation; a truncating open is re-done.
        assert_eq!(
            k.provider_open(
                Path::new(&cap),
                libc::O_WRONLY | libc::O_TRUNC,
                Mode::Kernel
            ),
            OpenDecision::ReopenWithoutTruncate
        );
        assert!(k.violations().iter().any(|v| v.contains("O_NOFOLLOW")));
    }
}
