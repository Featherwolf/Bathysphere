// SPDX-License-Identifier: GPL-2.0-or-later
//! Kit v0's probes, implemented in Rust (`tools/device-probe/bathys-probe.sh`).
//!
//! Each probe reads, writes its section of [`Facts::data`] (the same section and field names as
//! kit v0's `report.json`, schema `bathys-probe-report/0`) and fills the typed [`Summary`] that
//! the checklist results are computed from. They only read: files through [`crate::fsx`]
//! (regular files, bounded), `/proc` and `/sys`, read-only commands through the
//! [`crate::env::Runner`] allowlist, and D-Bus through [`crate::bus::Bus`] (owner checked first,
//! never auto-starting a service). The Phase H reads of SPEC §10.1 (logind, xe, platform-profile
//! handlers, `intel_pstate`, SMT, SoC slider, `oxp_ec`, file modes and groups, the
//! power-profiles-daemon properties, thermald/tuned/intel_lpmd) are in `phaseH`.

mod host;
mod power;
mod stack;
mod steam;

pub use power::x_root_size;
pub use stack::{gamescope_environment_file, version_from_binary, GAMESCOPE_ENV_KEYS, PACKAGES};
pub use steam::{listeners, Listener};

use std::collections::BTreeMap;
use std::time::Instant;

use serde::Serialize;
use serde_json::{Map, Value};

use crate::bus::Bus;
use crate::env::Env;

/// Typed results the checklist items are computed from (kit v0's shell globals).
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// Device profile: `deck-stock`, `steamos-other`, `cachyos-oxp3`, `cachyos-other`, `bazzite`, `other`.
    pub profile: String,
    /// Human device name.
    pub device: String,
    /// DMI `sys_vendor`.
    pub dmi_vendor: Option<String>,
    /// DMI `product_name`.
    pub dmi_product: Option<String>,
    /// DMI `board_name`.
    pub dmi_board: Option<String>,
    /// os-release `ID`.
    pub os_id: Option<String>,
    /// os-release `VERSION_ID`.
    pub os_version_id: Option<String>,
    /// os-release `BUILD_ID`.
    pub os_build_id: Option<String>,
    /// os-release `VARIANT_ID`.
    pub os_variant_id: Option<String>,
    /// A label for people.
    pub os_label: String,
    /// Kernel release.
    pub kernel: Option<String>,
    /// Landlock ABI.
    pub landlock_abi: Option<u32>,
    /// `available`, `not-built`, `disabled`, `error` or `unknown`.
    pub landlock_status: String,
    /// Active LSMs.
    pub lsm: Vec<String>,
    /// `full`, `reduced`, `none` or `unknown` (SPEC §5.1).
    pub sandbox: String,
    /// The `bwrap --unshare-all` test: `ok`, `failed`, `not-run`.
    pub bwrap_all: String,
    /// `unshare -Ur true`: `ok`, `failed`, `not-run`.
    pub unshare: String,
    /// seccomp: `yes` or `unknown`.
    pub seccomp: String,
    /// cgroup v2.
    pub cgroup_v2: bool,
    /// Controllers the user manager hands out.
    pub cgroup_controllers: Vec<String>,
    /// `systemctl --user is-system-running`.
    pub systemd_user: String,
    /// Unit states: `(scope, unit) -> (load, active, sub, file)`.
    pub units: BTreeMap<String, (String, String, String, String)>,
    /// `game`, `desktop` or `unknown`.
    pub mode: String,
    /// Over SSH.
    pub over_ssh: bool,
    /// gamescope version.
    pub gamescope_version: Option<String>,
    /// The environment file's X display.
    pub gamescope_x: Option<String>,
    /// Its X socket is live.
    pub gamescope_x_live: Option<bool>,
    /// Its Wayland socket is live.
    pub gamescope_wl_live: Option<bool>,
    /// The environment file's Wayland display.
    pub gamescope_wl: Option<String>,
    /// steamos-manager binary installed.
    pub som_binary: bool,
    /// Its package version.
    pub som_package: Option<String>,
    /// steamos-manager on the session bus: `yes`, `no`, `unknown`.
    pub som_running: String,
    /// steamos-manager on the system bus: `yes`, `no`, `unknown`.
    pub som_system: String,
    /// Its hardware interfaces (short names).
    pub som_interfaces: Vec<String>,
    /// `TdpLimit1` is there.
    pub tdp_limit1: bool,
    /// A remotes.d file mentions `TdpLimit1`.
    pub som_remote_tdp: bool,
    /// `RemoteInterface1.RemoteInterfaces`.
    pub som_relayed: Vec<String>,
    /// InputPlumber unit active.
    pub inputplumber_active: Option<bool>,
    /// power-profiles-daemon (or tuned-ppd) owns its name.
    pub ppd_owned: Option<bool>,
    /// Steam root (logical, `~`-form).
    pub steam_root: Option<String>,
    /// `native` or `flatpak`.
    pub steam_kind: Option<String>,
    /// Steam client branch.
    pub steam_branch: Option<String>,
    /// Steam client manifest version.
    pub steam_client_version: Option<String>,
    /// Steam is running.
    pub steam_running: bool,
    /// Steam uptime (s).
    pub steam_uptime: Option<u64>,
    /// CLSTAMP from steamui.
    pub clstamp: Option<String>,
    /// `webpack`, `vite`, `mixed`, `unknown`.
    pub bundler: String,
    /// Bundler confidence.
    pub bundler_confidence: String,
    /// Steam's debug flag exists.
    pub debug_flag: bool,
    /// `none`, `decky`, `bathysphere`, `decky-leftover`, `unknown`.
    pub debug_flag_creator: String,
    /// `none`, `loopback`, `any`, `other`, `unknown`.
    pub port8080: String,
    /// Decky installed.
    pub decky: bool,
    /// Decky's folder left behind.
    pub decky_leftover: bool,
    /// Decky plugin names (only used for notes; kept in the report as kit v0 does).
    pub decky_plugins: Vec<String>,
    /// Short-session tracker lines.
    pub tracker_lines: Option<u64>,
    /// `~/dot-steam.bak.*` folders.
    pub tracker_backups: u64,
    /// A Steam restart would be safe now.
    pub restart_safe: Option<bool>,
    /// Free MiB in the home folder.
    pub home_free_mib: Option<u64>,
    /// Internal panel size (from the connector's preferred mode, or X).
    pub display: Option<(u32, u32)>,
    /// Package versions the kit looks at.
    pub packages: BTreeMap<String, String>,
    /// Hardware monitor names.
    pub hwmon_names: Vec<String>,
    /// logind seat0 session is this user's active local session.
    pub logind_ok: Option<bool>,
    /// Why logind was not asked or did not answer (`logind_ok` is `None`): `no-system-bus`,
    /// `not-running` (nothing owns `org.freedesktop.login1`) or `no-answer`.
    pub logind_unknown: Option<String>,
    /// The Hw1 provider is present.
    pub hw1_present: bool,
}

/// What the kit v0 probes found.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// Kit v0's report sections.
    pub data: Map<String, Value>,
    /// Typed results.
    pub s: Summary,
    /// Notes for the developer about combinations that matter (kit v0's `summary.notes`).
    pub notes: Vec<String>,
    /// Per-probe time in ms.
    pub timings: Vec<(String, u64)>,
}

/// The kit v0 probes in order: id, checklist items, label.
pub const PROBES: &[(&str, &str, &str)] = &[
    ("device", "K0 G5", "Device model, CPU, GPU, memory"),
    ("os", "K0", "Operating system and kernel"),
    ("sandbox", "HS2 HS3 HS4", "Kernel security modules, user namespaces, seccomp, bubblewrap, cgroups"),
    ("systemd", "HS1", "Session services"),
    ("session", "HS1", "Game Mode or Desktop Mode"),
    ("gamescope", "L0-8 L1-5", "gamescope"),
    ("steamos-manager", "L0-1 L0-3 L0-12", "SteamOS Manager"),
    ("services", "L1-10 H2", "Input and power services, package versions"),
    ("steam", "K0", "Steam install and channel"),
    ("steamui", "K0", "Steam interface bundler"),
    ("decky", "K3", "Decky Loader"),
    ("debugflag", "K4", "Debug switch and local ports"),
    ("tracker", "K5", "Steam self-repair counter"),
    ("power", "H4 G6", "Power control files"),
    ("battery", "H4", "Battery and charger"),
    ("display", "K0 L1-5", "Display"),
    ("storage", "K0", "Free space"),
    ("phaseH", "H1 H2 H3 H4", "Hardware backends: logind, power-profiles-daemon, Hw1 provider, kernel files"),
];

/// Shared state while probing.
pub(crate) struct Ctx<'a> {
    pub env: &'a Env,
    pub bus: &'a dyn Bus,
    pub f: Facts,
    pub pkg_dbs: Vec<std::path::PathBuf>,
    pub procs: host::Procs,
}

/// Run every kit v0 probe.
pub fn collect(env: &Env, bus: &dyn Bus) -> Facts {
    let mut c = Ctx { env, bus, f: Facts::default(), pkg_dbs: host::pkg_dbs(env), procs: host::Procs::default() };
    for (id, _, _) in PROBES {
        let t = Instant::now();
        match *id {
            "device" => host::device(&mut c),
            "os" => host::os(&mut c),
            "sandbox" => host::sandbox(&mut c),
            "systemd" => host::systemd(&mut c),
            "session" => host::session(&mut c),
            "gamescope" => stack::gamescope(&mut c),
            "steamos-manager" => stack::steamos_manager(&mut c),
            "services" => stack::services(&mut c),
            "steam" => steam::steam(&mut c),
            "steamui" => steam::steamui(&mut c),
            "decky" => steam::decky(&mut c),
            "debugflag" => steam::debugflag(&mut c),
            "tracker" => steam::tracker(&mut c),
            "power" => power::power(&mut c),
            "battery" => power::battery(&mut c),
            "display" => power::display(&mut c),
            "storage" => power::storage(&mut c),
            "phaseH" => power::phase_h(&mut c),
            _ => {}
        }
        c.f.timings.push(((*id).to_owned(), t.elapsed().as_millis() as u64));
    }
    host::pick_profile(&mut c.f.s);
    notes(&mut c.f);
    c.f.data.insert("summary".into(), serde_json::to_value(&c.f.s).unwrap_or(Value::Null));
    c.f.data.insert("notes".into(), Value::from(c.f.notes.clone()));
    c.f
}

/// Kit v0's notes about combinations that matter for the plan.
fn notes(f: &mut Facts) {
    let s = &f.s;
    let mut n = Vec::new();
    if s.debug_flag_creator == "decky-leftover" {
        n.push("Steam's debug switch is still on although Decky was removed, so port 8080 opens whenever Steam starts. Nothing else may need it; the doctor never touches it.".to_owned());
    }
    if matches!(s.port8080.as_str(), "any" | "other") {
        n.push("Steam's debug port 8080 listens beyond this device. Treat that as a security problem.".into());
    }
    if let Some(l) = s.tracker_lines.filter(|l| *l > 0) {
        n.push(format!("Steam exited quickly {l} time(s) in a row just before this run. Do not restart Steam now: 3 in a row trigger its self-repair (re-plan B7)."));
    }
    if s.tracker_backups > 0 {
        n.push(format!("Steam has repaired itself before ({} ~/dot-steam.bak.* folder(s)).", s.tracker_backups));
    }
    if s.decky {
        if s.decky_plugins.iter().any(|p| p == "OXP3Deck") && s.som_remote_tdp {
            n.push("Decky's OXP3Deck is installed and a SteamOS Manager remotes.d file mentions TdpLimit1: OXP3Deck pauses its own TDP control while such a file exists (re-plan B10).".into());
        }
        if s.decky_plugins.iter().any(|p| p == "EnhancedGV") {
            n.push(
                "Decky's EnhancedGV is installed; it would draw a second panel next to Bathysphere's (re-plan B10)."
                    .into(),
            );
        }
        if s.bundler == "vite" {
            n.push("Steam's interface here is a Vite build; Decky 3.x supports only Webpack builds.".into());
        }
    }
    let oxp3 = s.dmi_vendor.as_deref() == Some("ONE-NETBOOK")
        && s.dmi_product.as_deref() == Some("ONEXPLAYER 3")
        && s.os_id.as_deref() == Some("cachyos");
    if oxp3 && !s.som_binary {
        n.push("steamos-manager is not installed. CachyOS's hardware detection does not set it up for the ONEXPLAYER 3; Steam's TDP slider and Bathysphere's hardware controls need it (re-plan B1, D15).".into());
    }
    if s.som_binary && s.som_running != "yes" {
        n.push("SteamOS Manager is installed but not running in this session (normal in Desktop Mode); its interfaces were not listed.".into());
    }
    if s.mode != "game" && oxp3 {
        n.push("Run this again over SSH while Game Mode is up to get the gamescope and SteamOS Manager answers from Game Mode.".into());
    }
    if s.sandbox == "none" {
        n.push("Without Landlock, Bathysphere refuses to start plugins on this system.".into());
    }
    f.notes = n;
}
