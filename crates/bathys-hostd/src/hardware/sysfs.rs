// SPDX-License-Identifier: GPL-2.0-or-later
//! Read-only sysfs and procfs reads under the configured root (`/` in production, a fixture tree
//! in tests): `system.info` (§5.3), the power supplies behind `battery.changed`, `power.ac` and
//! the rules' power context (§5.2, §11.8), `system.sensors.read` (§5.3) and the process scan of
//! the conflict table.
//!
//! Every file is opened non-blocking and must be a regular file; at most [`SMALL`] bytes are
//! read, so a FIFO, a device node or a huge file planted in the tree can neither hang hostd nor
//! exhaust it. Sensor files are read only when their mode grants others read (§5.3), and energy
//! counters (`energy_uj`) are never read. DMI serials are never read.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use bathys_proto::rpc::broker::{
    boot_id_for, BatteryInfo, BatterySensors, GpuSensors, OsInfo, Sensors, SystemInfo, ThrottleSensors,
};
use bathys_system::sysinfo::{ac_online, SysInfo};

use crate::types::PluginId;

/// The most bytes read from one sysfs or procfs file.
pub const SMALL: u64 = 64 * 1024;

/// Open `path` non-blocking (no FIFO can hang us), require a regular file, read ≤ [`SMALL`].
fn open_regular(path: &Path) -> Option<File> {
    use rustix::fs::{Mode, OFlags};
    let fd =
        rustix::fs::open(path, OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY, Mode::empty())
            .ok()?;
    let f = File::from(fd);
    f.metadata().ok().filter(|m| m.file_type().is_file())?;
    Some(f)
}

/// The text of a small regular file (lossy UTF-8), or `None`.
pub fn read_text(path: &Path) -> Option<String> {
    let f = open_regular(path)?;
    let mut buf = Vec::new();
    f.take(SMALL).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// The trimmed text of a small regular file, `None` when missing, unreadable or empty.
pub fn read_trimmed(path: &Path) -> Option<String> {
    read_text(path).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

/// Like [`read_trimmed`], but only when the file's mode grants others read (§5.3 sensors).
fn read_world(path: &Path) -> Option<String> {
    let f = open_regular(path)?;
    let m = f.metadata().ok()?;
    if m.permissions().mode() & 0o004 == 0 {
        return None;
    }
    let mut buf = Vec::new();
    f.take(SMALL).read_to_end(&mut buf).ok()?;
    let s = String::from_utf8_lossy(&buf).trim().to_owned();
    (!s.is_empty()).then_some(s)
}

fn read_world_num(path: &Path) -> Option<f64> {
    read_world(path)?.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn read_num(path: &Path) -> Option<f64> {
    read_trimmed(path)?.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Directory entries of `dir` sorted by name (empty when unreadable).
fn entries(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<(String, PathBuf)> =
        rd.filter_map(|e| e.ok()).filter_map(|e| Some((e.file_name().into_string().ok()?, e.path()))).collect();
    v.sort_by_key(|a| natural_key(&a.0));
    v
}

/// Sort `hwmon10` after `hwmon9`.
fn natural_key(s: &str) -> (String, u64) {
    let digits: String =
        s.chars().rev().take_while(|c| c.is_ascii_digit()).collect::<Vec<_>>().into_iter().rev().collect();
    let stem = s[..s.len() - digits.len()].to_owned();
    (stem, digits.parse().unwrap_or(0))
}

// ---------------------------------------------------------------------------------------------
// Power supplies
// ---------------------------------------------------------------------------------------------

/// The system battery as read from `power_supply`.
#[derive(Debug, Clone, PartialEq)]
pub struct Battery {
    /// Charge, 0–100.
    pub percent: u8,
    /// `status` is `Charging`.
    pub charging: bool,
    /// `status` is `Discharging`.
    pub discharging: bool,
    /// `status` (raw).
    pub status: String,
    dir: PathBuf,
}

/// Everything `power_supply` says that hostd uses.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PowerSupply {
    /// The system battery (`type` Battery, `scope` not Device, `present` not 0).
    pub battery: Option<Battery>,
    /// Some Mains or USB supply exists (not a peripheral).
    pub has_adapter: bool,
    /// One of them is online.
    pub adapter_online: bool,
}

impl PowerSupply {
    /// External power online (§5.2 `battery.changed.ac`, `power.ac`), by bathys-system's rule
    /// (`BatteryInfo.ac`): an adapter entry decides; without one the battery's status does;
    /// without a battery the device runs on mains.
    pub fn ac(&self) -> bool {
        ac_online(self.has_adapter.then_some(self.adapter_online), self.battery.as_ref().map(|b| b.discharging))
    }

    /// The `system.info` / `battery.changed` battery.
    pub fn battery_info(&self) -> Option<BatteryInfo> {
        self.battery.as_ref().map(|b| BatteryInfo { percent: b.percent, charging: b.charging, ac: self.ac() })
    }
}

/// Read `sys/class/power_supply` under `root`.
pub fn power_supply(root: &Path) -> PowerSupply {
    let mut out = PowerSupply::default();
    for (_, dir) in entries(&root.join("sys/class/power_supply")) {
        let read = |f: &str| read_trimmed(&dir.join(f));
        let Some(kind) = read("type") else { continue };
        if read("scope").is_some_and(|s| s.eq_ignore_ascii_case("device")) {
            continue;
        }
        if kind.eq_ignore_ascii_case("battery") {
            if out.battery.is_some() || read("present").is_some_and(|p| p == "0") {
                continue;
            }
            let num = |f: &str| read_num(&dir.join(f));
            let percent = match num("capacity") {
                Some(c) => Some(c),
                None => match (num("energy_now"), num("energy_full")) {
                    (Some(n), Some(f)) if f > 0.0 => Some(n * 100.0 / f),
                    _ => match (num("charge_now"), num("charge_full")) {
                        (Some(n), Some(f)) if f > 0.0 => Some(n * 100.0 / f),
                        _ => None,
                    },
                },
            };
            let Some(percent) = percent else { continue };
            let status = read("status").unwrap_or_default();
            out.battery = Some(Battery {
                percent: percent.round().clamp(0.0, 100.0) as u8,
                charging: status.eq_ignore_ascii_case("charging"),
                discharging: status.eq_ignore_ascii_case("discharging"),
                status,
                dir: dir.clone(),
            });
        } else if kind.eq_ignore_ascii_case("mains") || kind.to_ascii_lowercase().starts_with("usb") {
            out.has_adapter = true;
            if read("online").is_some_and(|o| o == "1") {
                out.adapter_online = true;
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// system.info
// ---------------------------------------------------------------------------------------------

/// `(sys_vendor, product_name)` for hostd's DMI table (empty when unreadable).
pub fn dmi(root: &Path) -> (String, String) {
    SysInfo::with_root(root).dmi()
}

/// The `system.info` result for `plugin` (§5.3).
pub fn system_info(root: &Path, plugin: &PluginId) -> SystemInfo {
    let si = SysInfo::with_root(root).system_info();
    let board = read_trimmed(&root.join("sys/class/dmi/id/board_name")).unwrap_or_default();
    let boot_uuid = read_trimmed(&root.join("proc/sys/kernel/random/boot_id"));
    SystemInfo {
        vendor: si.vendor,
        product: si.product,
        board,
        os: OsInfo { id: si.os.id, name: si.os.name, version: si.os.version },
        kernel: si.kernel,
        boot_id: boot_uuid.map(|u| boot_id_for(&u, plugin)).unwrap_or_default(),
        battery: power_supply(root).battery_info(),
        steamos: si.steamos,
    }
}

// ---------------------------------------------------------------------------------------------
// Processes and unit files (conflict table)
// ---------------------------------------------------------------------------------------------

/// The `comm` of every process under `<root>/proc` (each at most 16 bytes per the kernel).
pub fn process_names(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for (name, dir) in entries(&root.join("proc")) {
        if !name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if let Some(c) = read_trimmed(&dir.join("comm")) {
            out.push(c);
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Is a system unit file `unit` installed (`/etc/systemd/system`, `/usr/lib/systemd/system`,
/// `/lib/systemd/system`)? A template (`hhd@.service`) matches its file. Only file names are
/// checked: hostd never talks to the systemd system manager (§11.2).
pub fn unit_installed(root: &Path, unit: &str) -> bool {
    ["etc/systemd/system", "usr/lib/systemd/system", "lib/systemd/system"]
        .iter()
        .any(|d| std::fs::symlink_metadata(root.join(d).join(unit)).is_ok())
}

// ---------------------------------------------------------------------------------------------
// system.sensors.read
// ---------------------------------------------------------------------------------------------

/// The previous xe/i915 idle-residency sample of one plugin (`gpu.busyPct` is a delta, §5.3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IdleSample {
    /// When (monotonic).
    pub at: tokio::time::Instant,
    /// Idle residency in ms.
    pub idle_ms: f64,
}

struct Hwmon {
    name: String,
    dir: PathBuf,
}

fn hwmons(root: &Path) -> Vec<Hwmon> {
    entries(&root.join("sys/class/hwmon"))
        .into_iter()
        .map(|(_, dir)| Hwmon { name: read_world(&dir.join("name")).unwrap_or_default(), dir })
        .collect()
}

/// The `temp*_input` of `h` whose `temp*_label` is one of `labels` (in preference order).
fn temp_by_label(h: &Hwmon, labels: &[&str]) -> Option<f64> {
    let mut found: BTreeMap<usize, f64> = BTreeMap::new();
    for (name, path) in entries(&h.dir) {
        let Some(idx) = name.strip_prefix("temp").and_then(|r| r.strip_suffix("_label")) else { continue };
        let Some(label) = read_world(&path) else { continue };
        if let Some(rank) = labels.iter().position(|l| l.eq_ignore_ascii_case(&label)) {
            if let Some(v) = read_world_num(&h.dir.join(format!("temp{idx}_input"))) {
                found.entry(rank).or_insert(v);
            }
        }
    }
    found.into_values().next().map(|mc| mc / 1000.0)
}

fn cpu_temp(mons: &[Hwmon]) -> Option<f64> {
    for (driver, labels) in
        [("coretemp", &["Package id 0"][..]), ("k10temp", &["Tdie", "Tctl"][..]), ("zenpower", &["Tdie", "Tctl"][..])]
    {
        for h in mons.iter().filter(|h| h.name == driver) {
            if let Some(t) = temp_by_label(h, labels) {
                return Some(round(t, 1));
            }
            if driver != "coretemp" {
                if let Some(t) = read_world_num(&h.dir.join("temp1_input")) {
                    return Some(round(t / 1000.0, 1));
                }
            }
        }
    }
    None
}

/// Embedded-controller hwmon drivers whose fan is the device fan (tried first).
const EC_FANS: [&str; 6] = ["oxp_ec", "oxpec", "steamdeck_hwmon", "jupiter", "asus_ec_sensors", "gpd_fan"];

fn fan_rpm(mons: &[Hwmon]) -> Option<u32> {
    let ec = mons.iter().filter(|h| EC_FANS.contains(&h.name.as_str()));
    let rest = mons.iter().filter(|h| !EC_FANS.contains(&h.name.as_str()));
    ec.chain(rest)
        .find_map(|h| read_world_num(&h.dir.join("fan1_input")))
        .filter(|v| *v >= 0.0 && *v < f64::from(u32::MAX))
        .map(|v| v as u32)
}

fn throttle_ms(root: &Path) -> Option<u64> {
    let mut total: Option<u64> = None;
    for (name, dir) in entries(&root.join("sys/devices/system/cpu")) {
        if !name.strip_prefix("cpu").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
            continue;
        }
        if let Some(v) = read_world_num(&dir.join("thermal_throttle/package_throttle_total_time_ms")) {
            if v >= 0.0 {
                total = Some(total.unwrap_or(0).saturating_add(v as u64));
            }
        }
    }
    total
}

/// What one GPU exposes.
struct GpuRead {
    busy: Option<f64>,
    idle_ms: Option<f64>,
    cur: Option<u32>,
    act: Option<u32>,
    reasons: Option<Vec<String>>,
}

fn mhz(v: f64) -> Option<u32> {
    (0.0..1.0e6).contains(&v).then_some(v.round() as u32)
}

/// `pp_dpm_sclk`'s current level (`1: 1600Mhz *`).
fn amdgpu_sclk(text: &str) -> Option<u32> {
    let line = text.lines().find(|l| l.trim_end().ends_with('*'))?;
    let val = line.split(':').nth(1)?.trim().trim_end_matches('*').trim();
    let num: String = val.chars().take_while(|c| c.is_ascii_digit()).collect();
    num.parse().ok()
}

fn reasons_in(dir: &Path, prefix: &str) -> Option<Vec<String>> {
    let list = entries(dir);
    if list.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    let mut any = false;
    for (name, path) in list {
        let Some(reason) = name.strip_prefix(prefix) else { continue };
        if reason.is_empty() || !reason.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            continue;
        }
        any = true;
        if read_world(&path).is_some_and(|v| v == "1") {
            out.push(reason.to_owned());
        }
    }
    any.then_some(out)
}

fn gpu_read(card: &Path, dev: &Path, driver: &str, clocks: bool) -> Option<GpuRead> {
    match driver {
        "amdgpu" => {
            let busy = read_world_num(&dev.join("gpu_busy_percent"));
            let cur = if clocks { read_world(&dev.join("pp_dpm_sclk")).and_then(|t| amdgpu_sclk(&t)) } else { None };
            let act = if clocks {
                entries(&dev.join("hwmon"))
                    .into_iter()
                    .find_map(|(_, h)| read_world_num(&h.join("freq1_input")))
                    .and_then(|hz| mhz(hz / 1.0e6))
            } else {
                None
            };
            Some(GpuRead { busy, idle_ms: None, cur, act, reasons: None })
        }
        "xe" => {
            let gt = dev.join("tile0/gt0");
            let idle_ms = read_world_num(&gt.join("gtidle/idle_residency_ms"));
            let freq = gt.join("freq0");
            let cur = if clocks { read_world_num(&freq.join("cur_freq")).and_then(mhz) } else { None };
            let act = if clocks { read_world_num(&freq.join("act_freq")).and_then(mhz) } else { None };
            Some(GpuRead { busy: None, idle_ms, cur, act, reasons: reasons_in(&freq.join("throttle"), "reason_") })
        }
        "i915" => {
            let gt = card.join("gt/gt0");
            let idle_ms = read_world_num(&gt.join("rc6_residency_ms"));
            let cur = if clocks { read_world_num(&gt.join("rps_cur_freq_mhz")).and_then(mhz) } else { None };
            let act = if clocks { read_world_num(&gt.join("rps_act_freq_mhz")).and_then(mhz) } else { None };
            Some(GpuRead { busy: None, idle_ms, cur, act, reasons: reasons_in(&gt, "throttle_reason_") })
        }
        _ => None,
    }
}

fn gpu_sensors(root: &Path, clocks: bool, prev: Option<IdleSample>) -> (Option<GpuSensors>, Option<IdleSample>) {
    for (name, card) in entries(&root.join("sys/class/drm")) {
        if !name.strip_prefix("card").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
            continue;
        }
        let dev = card.join("device");
        let Some(driver) = std::fs::read_link(dev.join("driver"))
            .ok()
            .and_then(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_owned))
        else {
            continue;
        };
        let Some(r) = gpu_read(&card, &dev, &driver, clocks) else { continue };
        let now = tokio::time::Instant::now();
        let mut busy = r.busy.map(|b| round(b.clamp(0.0, 100.0), 1));
        let sample = r.idle_ms.map(|idle_ms| IdleSample { at: now, idle_ms });
        if let (Some(s), Some(p)) = (sample, prev) {
            let wall = now.duration_since(p.at).as_secs_f64() * 1000.0;
            if wall > 0.0 && wall <= 10_000.0 && s.idle_ms >= p.idle_ms {
                busy = Some(round((100.0 - (s.idle_ms - p.idle_ms) / wall * 100.0).clamp(0.0, 100.0), 1));
            }
        }
        let g = GpuSensors { busy_pct: busy, cur_mhz: r.cur, act_mhz: r.act, reasons: r.reasons };
        let empty = g == GpuSensors::default();
        return ((!empty).then_some(g), sample);
    }
    (None, None)
}

fn battery_sensors(ps: &PowerSupply) -> Option<BatterySensors> {
    let b = ps.battery.as_ref()?;
    let w = |f: &str| read_world_num(&b.dir.join(f));
    let power_w = w("power_now").map(|uw| uw / 1.0e6).or_else(|| Some(w("current_now")? * w("voltage_now")? / 1.0e12));
    let mut out = BatterySensors::default();
    if let Some(p) = power_w.map(f64::abs) {
        out.draw_w = Some(round(
            if b.discharging {
                p
            } else if b.charging {
                -p
            } else {
                p
            },
            2,
        ));
    }
    let (now, full, rate) = match (w("energy_now"), w("energy_full"), w("power_now")) {
        (Some(n), f, Some(r)) => (Some(n), f, Some(r)),
        _ => (w("charge_now"), w("charge_full"), w("current_now")),
    };
    if let (Some(now), Some(rate)) = (now, rate.map(f64::abs)) {
        if rate > 0.0 {
            if b.discharging {
                out.time_left_min = Some(round(now / rate * 60.0, 1));
            } else if b.charging {
                if let Some(full) = full.filter(|f| *f >= now) {
                    out.time_to_full_min = Some(round((full - now) / rate * 60.0, 1));
                }
            }
        }
    }
    (out != BatterySensors::default()).then_some(out)
}

fn round(v: f64, places: i32) -> f64 {
    let m = 10f64.powi(places);
    (v * m).round() / m
}

/// `system.sensors.read` without `packageW` (the caller adds it from the provider). `clocks`:
/// `gpuClocks` was asked and a surface of the plugin is open. Returns the plugin's new idle
/// sample for the next call.
pub fn sensors(root: &Path, clocks: bool, prev: Option<IdleSample>) -> (Sensors, Option<IdleSample>) {
    let mons = hwmons(root);
    let (gpu, sample) = gpu_sensors(root, clocks, prev);
    let ps = power_supply(root);
    let s = Sensors {
        cpu_temp_c: cpu_temp(&mons),
        gpu,
        throttle: throttle_ms(root).map(|ms| ThrottleSensors { cpu_ms: Some(ms) }),
        fan_rpm: fan_rpm(&mons),
        battery: battery_sensors(&ps),
        package_w: None,
    };
    (s, sample)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn put(root: &Path, rel: &str, text: &str, mode: u32) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        // A file put earlier may be read-only, which only root could write through.
        let _ = fs::remove_file(&p);
        fs::write(&p, text).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn power_supply_battery_and_adapter() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        put(r, "sys/class/power_supply/BAT0/type", "Battery\n", 0o444);
        put(r, "sys/class/power_supply/BAT0/capacity", "57\n", 0o444);
        put(r, "sys/class/power_supply/BAT0/status", "Discharging\n", 0o444);
        put(r, "sys/class/power_supply/hidpp_battery_0/type", "Battery\n", 0o444);
        put(r, "sys/class/power_supply/hidpp_battery_0/scope", "Device\n", 0o444);
        put(r, "sys/class/power_supply/ACAD/type", "Mains\n", 0o444);
        put(r, "sys/class/power_supply/ACAD/online", "0\n", 0o444);
        // bathys-system's `BatteryInfo` reads the same tree to the same values.
        let system = || {
            SysInfo::with_root(r).battery().map(|b| BatteryInfo { percent: b.percent, charging: b.charging, ac: b.ac })
        };
        let ps = power_supply(r);
        assert_eq!(ps.battery_info(), Some(BatteryInfo { percent: 57, charging: false, ac: false }));
        assert_eq!(ps.battery_info(), system());
        put(r, "sys/class/power_supply/ACAD/online", "1\n", 0o444);
        put(r, "sys/class/power_supply/BAT0/status", "Charging\n", 0o444);
        assert_eq!(power_supply(r).battery_info(), Some(BatteryInfo { percent: 57, charging: true, ac: true }));
        assert_eq!(power_supply(r).battery_info(), system());
        // Unplugged while held at a charge limit: the adapter decides, not the status.
        put(r, "sys/class/power_supply/ACAD/online", "0\n", 0o444);
        put(r, "sys/class/power_supply/BAT0/status", "Not charging\n", 0o444);
        assert!(!power_supply(r).ac());
        assert_eq!(power_supply(r).battery_info(), system());
        // No supplies at all: a desktop on mains, no battery.
        let e = tempfile::tempdir().unwrap();
        let ps = power_supply(e.path());
        assert!(ps.ac() && ps.battery_info().is_none());
    }

    #[test]
    fn fifo_and_devices_never_hang() {
        let d = tempfile::tempdir().unwrap();
        let fifo = d.path().join("fifo");
        rustix::fs::mknodat(rustix::fs::CWD, &fifo, rustix::fs::FileType::Fifo, rustix::fs::Mode::from(0o644), 0)
            .unwrap();
        assert_eq!(read_text(&fifo), None);
        assert_eq!(read_text(Path::new("/dev/zero")), None);
    }

    #[test]
    fn system_info_shape_and_boot_id() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        put(r, "sys/class/dmi/id/sys_vendor", "Valve\n", 0o444);
        put(r, "sys/class/dmi/id/product_name", "Galileo\n", 0o444);
        put(r, "sys/class/dmi/id/board_name", "Galileo\n", 0o444);
        put(r, "sys/class/dmi/id/product_serial", "SECRET-SERIAL\n", 0o400);
        put(r, "etc/os-release", "ID=steamos\nNAME=\"SteamOS\"\nVERSION_ID=3.7\n", 0o444);
        put(r, "proc/sys/kernel/osrelease", "6.11.11-valve\n", 0o444);
        put(r, "proc/sys/kernel/random/boot_id", "6f1d6f9e-5a3b-4c55-9e0a-1d2c3b4a5f60\n", 0o444);
        let a = PluginId::new("io.example.hw.a").unwrap();
        let b = PluginId::new("io.example.hw.b").unwrap();
        let i = system_info(r, &a);
        assert_eq!((i.vendor.as_str(), i.product.as_str(), i.board.as_str()), ("Valve", "Galileo", "Galileo"));
        assert!(i.steamos);
        assert_eq!(i.os.version, "3.7");
        assert_eq!(i.boot_id.len(), 32);
        assert_ne!(i.boot_id, system_info(r, &b).boot_id, "per-plugin boot id");
        assert!(i.battery.is_none());
        let json = serde_json::to_string(&i).unwrap();
        assert!(!json.contains("SECRET"), "serials are never read");
    }

    #[tokio::test(start_paused = true)]
    async fn sensors_follow_the_spec_sources() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        put(r, "sys/class/hwmon/hwmon0/name", "coretemp\n", 0o444);
        put(r, "sys/class/hwmon/hwmon0/temp1_label", "Core 0\n", 0o444);
        put(r, "sys/class/hwmon/hwmon0/temp1_input", "40000\n", 0o444);
        put(r, "sys/class/hwmon/hwmon0/temp2_label", "Package id 0\n", 0o444);
        put(r, "sys/class/hwmon/hwmon0/temp2_input", "61500\n", 0o444);
        put(r, "sys/class/hwmon/hwmon1/name", "oxp_ec\n", 0o444);
        put(r, "sys/class/hwmon/hwmon1/fan1_input", "3120\n", 0o444);
        // A file without world read is never read.
        put(r, "sys/class/hwmon/hwmon2/name", "nct6775\n", 0o444);
        put(r, "sys/class/hwmon/hwmon2/fan1_input", "999\n", 0o440);
        put(r, "sys/devices/system/cpu/cpu0/thermal_throttle/package_throttle_total_time_ms", "100\n", 0o444);
        put(r, "sys/devices/system/cpu/cpu1/thermal_throttle/package_throttle_total_time_ms", "100\n", 0o444);
        put(r, "sys/class/power_supply/BAT0/type", "Battery\n", 0o444);
        put(r, "sys/class/power_supply/BAT0/capacity", "50\n", 0o444);
        put(r, "sys/class/power_supply/BAT0/status", "Discharging\n", 0o444);
        put(r, "sys/class/power_supply/BAT0/power_now", "12500000\n", 0o444);
        put(r, "sys/class/power_supply/BAT0/energy_now", "25000000\n", 0o444);
        put(r, "sys/class/power_supply/BAT0/energy_full", "50000000\n", 0o444);
        // An xe GPU.
        let dev = r.join("sys/class/drm/card0/device");
        fs::create_dir_all(&dev).unwrap();
        fs::create_dir_all(r.join("drivers/xe")).unwrap();
        std::os::unix::fs::symlink(r.join("drivers/xe"), dev.join("driver")).unwrap();
        put(r, "sys/class/drm/card0/device/tile0/gt0/gtidle/idle_residency_ms", "1000\n", 0o444);
        put(r, "sys/class/drm/card0/device/tile0/gt0/freq0/cur_freq", "1800\n", 0o444);
        put(r, "sys/class/drm/card0/device/tile0/gt0/freq0/act_freq", "1750\n", 0o444);
        put(r, "sys/class/drm/card0/device/tile0/gt0/freq0/throttle/reason_pl1", "1\n", 0o444);
        put(r, "sys/class/drm/card0/device/tile0/gt0/freq0/throttle/reason_thermal", "0\n", 0o444);
        put(r, "sys/class/drm/card0/device/tile0/gt0/freq0/throttle/status", "1\n", 0o444);

        let (s, sample) = sensors(r, false, None);
        assert_eq!(s.cpu_temp_c, Some(61.5));
        assert_eq!(s.fan_rpm, Some(3120));
        assert_eq!(s.throttle, Some(ThrottleSensors { cpu_ms: Some(200) }));
        let b = s.battery.clone().unwrap();
        assert_eq!(b.draw_w, Some(12.5));
        assert_eq!(b.time_left_min, Some(120.0));
        let g = s.gpu.clone().unwrap();
        assert_eq!(g.busy_pct, None, "first call: no busy figure");
        assert_eq!((g.cur_mhz, g.act_mhz), (None, None), "clocks only when asked");
        assert_eq!(g.reasons, Some(vec!["pl1".to_owned()]));
        // One second later the GPU was idle for 250 ms: 75 % busy.
        tokio::time::advance(std::time::Duration::from_secs(1)).await;
        put(r, "sys/class/drm/card0/device/tile0/gt0/gtidle/idle_residency_ms", "1250\n", 0o444);
        let (s, _) = sensors(r, true, sample);
        let g = s.gpu.unwrap();
        assert_eq!(g.busy_pct, Some(75.0));
        assert_eq!((g.cur_mhz, g.act_mhz), (Some(1800), Some(1750)));
        // A sample older than 10 s gives no figure.
        tokio::time::advance(std::time::Duration::from_secs(11)).await;
        let (s, _) = sensors(r, false, sample);
        assert_eq!(s.gpu.unwrap().busy_pct, None);
    }

    #[test]
    fn amdgpu_levels() {
        assert_eq!(amdgpu_sclk("0: 200Mhz\n1: 1600Mhz *\n"), Some(1600));
        assert_eq!(amdgpu_sclk("0: 200Mhz\n"), None);
        assert_eq!(natural_key("hwmon10").1, 10);
    }
}
