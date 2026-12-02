// SPDX-License-Identifier: GPL-2.0-or-later
//! Fake device roots for the doctor, ported from kit v0's `tools/device-probe/test/fixtures.py`:
//! a stock Steam Deck LCD on SteamOS stable with a Webpack Steam interface, a Deck OLED on the
//! beta branch with a Vite interface in Game Mode, the ONEXPLAYER 3 on CachyOS with steamos-manager
//! and Decky, the same without steamos-manager and with Decky's leftovers, a ROG Ally on Bazzite
//! with Flatpak Steam, and a Deck whose home path has spaces, quotes and non-ASCII letters.
//!
//! Personal data is planted on purpose (Steam IDs, persona and account names, MAC, IP and e-mail
//! addresses, UUIDs, host names, serials, root-only counter values) so the tests can check that
//! none of it reaches any file of the archive.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bathys_doctor::bus::{introspection_xml, BusKind, FakeBus, IfaceSpec};
use bathys_doctor::env::{Env, LandlockAnswer, ScriptedRunner};
use serde_json::{json, Value};

pub const STEAMID: &str = "76561198012345678";
pub const ACCOUNT_ID: &str = "52079950";
pub const PERSONA: &str = "ZorblaxTheGreat";
pub const ACCOUNT_NAME: &str = "zorblax_acct";
pub const MAC: &str = "aa:bb:cc:dd:ee:ff";
pub const LAN_IP: &str = "192.168.1.23";
pub const IPV6: &str = "fe80::1ff:fe23:4567:890a";
pub const UUID: &str = "123e4567-e89b-12d3-a456-426614174000";
pub const EMAIL: &str = "zorblax@example.com";
pub const ENERGY_SECRET: &str = "987654321";
pub const LIMIT_SECRET: &str = "31415926";
pub const PERSONA_U: &str = "Z\u{f6}rblax \u{dc}nicode";
pub const STEAMID_U: &str = "76561198087654321";

const SOM: &str = "com.steampowered.SteamOSManager1";

/// A fake root, a scripted runner, a fake bus and the expectations for one doctor run.
pub struct Fixture {
    pub name: &'static str,
    pub user: String,
    pub home: String,
    pub hostname: String,
    pub uid: u32,
    pub files: Vec<(String, Vec<u8>, u32)>,
    pub links: Vec<(String, String)>,
    pub sockets: Vec<String>,
    pub fifos: Vec<String>,
    pub dirs: Vec<String>,
    pub runner: ScriptedRunner,
    pub bus: FakeBus,
    pub vars: BTreeMap<String, String>,
    pub landlock: LandlockAnswer,
    pub forbidden: Vec<String>,
    /// JSON pointer into the facts → expected value.
    pub expect: Vec<(&'static str, Value)>,
    /// Tags that must appear in the redacted facts (the planted data was found and replaced).
    pub expect_redacted: Vec<&'static str>,
    pub expect_notes: Vec<&'static str>,
    pub forbid_notes: Vec<&'static str>,
    /// Result id → expected status.
    pub expect_status: Vec<(&'static str, &'static str)>,
}

impl Fixture {
    pub fn new(name: &'static str, user: &str, home: &str, hostname: &str) -> Fixture {
        let uid = 1000;
        Fixture {
            name,
            user: user.into(),
            home: home.into(),
            hostname: hostname.into(),
            uid,
            files: vec![],
            links: vec![],
            sockets: vec![],
            fifos: vec![],
            dirs: vec![],
            runner: ScriptedRunner::new(),
            bus: FakeBus::empty(),
            vars: BTreeMap::new(),
            landlock: LandlockAnswer::Unknown,
            forbidden: vec![
                STEAMID,
                ACCOUNT_ID,
                PERSONA,
                ACCOUNT_NAME,
                MAC,
                LAN_IP,
                IPV6,
                UUID,
                EMAIL,
                ENERGY_SECRET,
                LIMIT_SECRET,
            ]
            .into_iter()
            .map(String::from)
            .chain([format!("/home/{user}"), format!("/var/home/{user}")])
            .collect(),
            expect: vec![],
            expect_redacted: vec![],
            expect_notes: vec![],
            forbid_notes: vec![],
            expect_status: vec![],
        }
    }

    fn p(&self, path: &str) -> String {
        match path.strip_prefix("~/") {
            Some(rest) => format!("{}/{rest}", self.home),
            None => path.to_owned(),
        }
    }

    pub fn file(&mut self, path: &str, content: impl AsRef<[u8]>) {
        self.file_mode(path, content, 0o644);
    }

    pub fn file_mode(&mut self, path: &str, content: impl AsRef<[u8]>, mode: u32) {
        let p = self.p(path);
        self.files.retain(|f| f.0 != p);
        self.files.push((p, content.as_ref().to_vec(), mode));
    }

    pub fn link(&mut self, path: &str, target: &str) {
        let p = self.p(path);
        self.links.push((p, target.into()));
    }

    pub fn sock(&mut self, path: &str) {
        let p = self.p(path);
        self.sockets.push(p);
    }

    pub fn mkdir(&mut self, path: &str) {
        let p = self.p(path);
        self.dirs.push(p);
    }

    pub fn rule(&mut self, prefix: &str, code: i32, out: &str) {
        let r = std::mem::take(&mut self.runner);
        self.runner = r.rule(prefix, code, out);
    }

    /// Materialise below `root`.
    pub fn build(&self, root: &Path) {
        let at = |p: &str| root.join(p.trim_start_matches('/'));
        for d in &self.dirs {
            std::fs::create_dir_all(at(d)).unwrap();
        }
        std::fs::create_dir_all(at(&self.home)).unwrap();
        for (p, data, mode) in &self.files {
            let f = at(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, data).unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(*mode)).unwrap();
        }
        for (p, t) in &self.links {
            let f = at(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(t, &f).unwrap();
        }
        for s in &self.sockets {
            let f = at(s);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            let _ = std::os::unix::net::UnixListener::bind(&f).unwrap();
        }
        for s in &self.fifos {
            let f = at(s);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            let c = std::ffi::CString::new(f.to_str().unwrap()).unwrap();
            // SAFETY: mkfifo on a fresh path.
            assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o644) }, 0);
        }
    }

    pub fn env(self_: &mut Fixture, root: &Path) -> (Env, Arc<ScriptedRunner>) {
        let runner = Arc::new(std::mem::take(&mut self_.runner));
        let mut env = Env::fake(root, &self_.home, &self_.user, self_.uid, runner.clone());
        env.vars = self_.vars.clone();
        env.landlock = self_.landlock;
        (env, runner)
    }
}

// ---------------------------------------------------------------------------------------------
// Shared pieces
// ---------------------------------------------------------------------------------------------

fn dmi(fx: &mut Fixture, vendor: &str, product: &str, board: &str, bios: &str, family: &str) {
    let d = "/sys/class/dmi/id/";
    fx.file(&format!("{d}sys_vendor"), format!("{vendor}\n"));
    fx.file(&format!("{d}product_name"), format!("{product}\n"));
    fx.file(&format!("{d}product_family"), format!("{family}\n"));
    fx.file(&format!("{d}product_version"), "1\n");
    fx.file(&format!("{d}board_vendor"), format!("{vendor}\n"));
    fx.file(&format!("{d}board_name"), format!("{board}\n"));
    fx.file(&format!("{d}bios_version"), format!("{bios}\n"));
    // Present on real systems, root-only, and never read.
    fx.file_mode(&format!("{d}product_serial"), "SERIAL-DO-NOT-READ\n", 0o400);
    fx.file_mode(&format!("{d}product_uuid"), format!("{UUID}\n"), 0o400);
    fx.forbidden.push("SERIAL-DO-NOT-READ".into());
}

fn kernel(fx: &mut Fixture, release: &str, lsm: &str, abi: u32, userns_clone: Option<&str>, selinux: Option<&str>) {
    fx.file("/proc/sys/kernel/osrelease", format!("{release}\n"));
    let h = fx.hostname.clone();
    fx.file("/proc/sys/kernel/hostname", format!("{h}\n"));
    fx.file("/etc/hostname", format!("{h}\n"));
    fx.file("/sys/kernel/security/lsm", lsm);
    fx.file("/proc/sys/user/max_user_namespaces", "61514\n");
    if let Some(u) = userns_clone {
        fx.file("/proc/sys/kernel/unprivileged_userns_clone", format!("{u}\n"));
    }
    fx.file("/proc/sys/kernel/yama/ptrace_scope", "1\n");
    fx.file(
        "/proc/sys/kernel/seccomp/actions_avail",
        "kill_process kill_thread trap errno user_notif trace log allow\n",
    );
    fx.file("/proc/self/status", "Name:\tsh\nUid:\t1000\t1000\t1000\t1000\nGroups:\t998 1000\nNoNewPrivs:\t0\nSeccomp:\t0\nSeccomp_filters:\t0\n");
    let u = fx.user.clone();
    fx.file("/etc/group", format!("root:x:0:\nvideo:x:998:{u}\n{u}:x:1000:\noxp3-hw:x:970:\n"));
    if let Some(s) = selinux {
        fx.file("/sys/fs/selinux/enforce", s);
    }
    fx.landlock = LandlockAnswer::Abi(abi);
}

fn cpu(fx: &mut Fixture, vendor: &str, model: &str, threads: usize, mem_kb: u64) {
    let mut s = String::new();
    for i in 0..threads {
        s.push_str(&format!("processor\t: {i}\nvendor_id\t: {vendor}\nmodel name\t: {model}\n\n"));
    }
    fx.file("/proc/cpuinfo", s);
    fx.file("/proc/meminfo", format!("MemTotal:       {mem_kb} kB\nMemFree:        1000000 kB\n"));
}

fn gpu(fx: &mut Fixture, card: &str, vid: &str, did: &str, driver: &str) {
    fx.file(&format!("/sys/class/drm/{card}/device/vendor"), format!("{vid}\n"));
    fx.file(&format!("/sys/class/drm/{card}/device/device"), format!("{did}\n"));
    fx.link(&format!("/sys/class/drm/{card}/device/driver"), &format!("../../../../bus/pci/drivers/{driver}"));
}

fn connector(fx: &mut Fixture, name: &str, status: &str, modes: &[&str]) {
    fx.file(&format!("/sys/class/drm/{name}/status"), format!("{status}\n"));
    fx.file(&format!("/sys/class/drm/{name}/modes"), modes.iter().map(|m| format!("{m}\n")).collect::<String>());
    fx.file_mode(
        &format!("/sys/class/drm/{name}/edid"),
        b"\x00\xff\xff\xff\xff\xff\xff\x00EDID-SERIAL-DO-NOT-READ",
        0o444,
    );
    fx.forbidden.push("EDID-SERIAL-DO-NOT-READ".into());
}

fn processes(fx: &mut Fixture, comms: &[&str], uptime: u64, steam_uptime: Option<u64>, webhelper: Option<&[&str]>) {
    fx.file("/proc/uptime", format!("{uptime}.00 {}.00\n", uptime * 3));
    let mut pid = 1000;
    for c in comms {
        pid += 1;
        fx.file(&format!("/proc/{pid}/comm"), format!("{c}\n"));
        if *c == "steam" {
            if let Some(su) = steam_uptime {
                let start = (uptime - su) * 100;
                let mut f = vec![pid.to_string(), "(steam)".into(), "S".into()];
                f.extend(std::iter::repeat_n("0".to_string(), 18));
                f.push(start.to_string());
                f.extend(std::iter::repeat_n("0".to_string(), 30));
                fx.file(&format!("/proc/{pid}/stat"), format!("{}\n", f.join(" ")));
            }
        }
        if *c == "steamwebhelper" {
            if let Some(w) = webhelper {
                fx.file(&format!("/proc/{pid}/cmdline"), format!("{}\0", w.join("\0")));
            }
        }
    }
}

fn pacman(fx: &mut Fixture, dbpath: &str, pkgs: &[(&str, &str)]) {
    for (n, v) in pkgs {
        fx.file(
            &format!("{dbpath}/local/{n}-{v}/desc"),
            format!("%NAME%\n{n}\n\n%VERSION%\n{v}\n\n%DESC%\nfixture\n\n"),
        );
    }
}

fn tcp(fx: &mut Fixture, listeners: &[(&str, &str)], family: &str) {
    let mut s = String::from(
        "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n",
    );
    for (i, (a, p)) in listeners.iter().enumerate() {
        let rem = "0".repeat(a.len());
        s.push_str(&format!("   {i}: {a}:{p} {rem}:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 {} 1 0000000000000000 100 0 0 10 0\n", 40000 + i));
    }
    let lo = if family == "tcp" { "0100007F".to_string() } else { format!("{}01000000", "0".repeat(24)) };
    s.push_str(&format!(
        "   9: {lo}:1F90 {lo}:D431 01 00000000:00000000 00:00000000 00000000  1000        0 49999 1\n"
    ));
    fx.file(&format!("/proc/net/{family}"), s);
}

type Unit<'a> = (&'a str, (&'a str, &'a str, &'a str, &'a str));

fn units(fx: &mut Fixture, user: &[Unit<'_>], system: &[Unit<'_>], hhd: &str) {
    let blocks = |us: &[Unit<'_>]| {
        us.iter()
            .map(|(n, (l, a, s, f))| {
                format!("Id={n}\nLoadState={l}\nActiveState={a}\nSubState={s}\nUnitFileState={f}\n")
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    fx.rule("systemctl --user is-system-running", 0, "running\n");
    let u = blocks(user);
    let s = blocks(system);
    fx.rule("systemctl --user --no-pager show", 0, &u);
    fx.rule("systemctl --system --no-pager show", 0, &s);
    fx.rule("systemctl --system --no-pager list-units", 0, hhd);
}

fn common_stubs(fx: &mut Fixture, bwrap_ok: bool) {
    fx.rule("unshare -Ur", 0, "");
    fx.rule("bwrap --version", 0, "bubblewrap 0.11.0\n");
    if bwrap_ok {
        fx.rule("bwrap --unshare", 0, "");
    } else {
        fx.rule("bwrap --unshare", 1, "bwrap: setting up uid map: Permission denied\n");
    }
}

fn som(fx: &mut Fixture, ifaces: &[IfaceSpec<'_>], values: &[(&str, &[(&str, &str)])]) {
    let xml = introspection_xml(ifaces);
    let mut bus = std::mem::take(&mut fx.bus).own(BusKind::Session, SOM).with_xml(
        BusKind::Session,
        SOM,
        "/com/steampowered/SteamOSManager1",
        &xml,
    );
    for (iface, props) in values {
        bus = bus.with_props(BusKind::Session, SOM, iface, props);
    }
    fx.bus = bus;
}

fn deck_som(fx: &mut Fixture, leak: Option<&str>) {
    let mut ifaces: Vec<IfaceSpec<'_>> = vec![
        (
            "com.steampowered.SteamOSManager1.Manager2",
            &[("property", "DeviceModel", "(ss)", "read"), ("method", "ReloadConfig", "", "")],
        ),
        (
            "com.steampowered.SteamOSManager1.TdpLimit1",
            &[
                ("property", "TdpLimit", "u", "readwrite"),
                ("property", "TdpLimitMax", "u", "read"),
                ("property", "TdpLimitMin", "u", "read"),
            ],
        ),
        (
            "com.steampowered.SteamOSManager1.GpuPerformanceLevel1",
            &[("property", "GpuPerformanceLevel", "s", "readwrite")],
        ),
        (
            "com.steampowered.SteamOSManager1.BatteryChargeLimit1",
            &[("property", "MaxChargeLevel", "i", "readwrite"), ("property", "SuggestedMinimumLimit", "i", "read")],
        ),
        (
            "com.steampowered.SteamOSManager1.PerformanceProfile1",
            &[("property", "PerformanceProfile", "s", "readwrite")],
        ),
        ("org.freedesktop.DBus.Introspectable", &[("method", "Introspect", "", "")]),
    ];
    if leak.is_some() {
        ifaces.push(("com.steampowered.SteamOSManager1.TestLeak1", &[("property", "Note", "s", "read")]));
    }
    let leak_v = leak.unwrap_or("").to_owned();
    let values: Vec<(&str, Vec<(&str, &str)>)> = vec![
        ("com.steampowered.SteamOSManager1.Manager2", vec![("DeviceModel", "\"steam_deck\" \"Jupiter\"")]),
        (
            "com.steampowered.SteamOSManager1.TdpLimit1",
            vec![("TdpLimit", "15"), ("TdpLimitMax", "15"), ("TdpLimitMin", "3")],
        ),
        ("com.steampowered.SteamOSManager1.GpuPerformanceLevel1", vec![("GpuPerformanceLevel", "\"auto\"")]),
        (
            "com.steampowered.SteamOSManager1.BatteryChargeLimit1",
            vec![("MaxChargeLevel", "-1"), ("SuggestedMinimumLimit", "10")],
        ),
        ("com.steampowered.SteamOSManager1.PerformanceProfile1", vec![("PerformanceProfile", "\"balanced\"")]),
        ("com.steampowered.SteamOSManager1.TestLeak1", vec![("Note", leak_v.as_str())]),
    ];
    let v: Vec<(&str, &[(&str, &str)])> = values.iter().map(|(i, p)| (*i, p.as_slice())).collect();
    som(fx, &ifaces, &v);
}

fn loginusers(extra: &str) -> String {
    format!("\"users\"\n{{\n\t\"{STEAMID}\"\n\t{{\n\t\t\"AccountName\"\t\t\"{ACCOUNT_NAME}\"\n\t\t\"PersonaName\"\t\t\"{PERSONA}\"\n\t\t\"RememberPassword\"\t\t\"1\"\n\t\t\"MostRecent\"\t\t\"1\"\n\t}}\n{extra}}}\n")
}

fn steam_root(fx: &mut Fixture, rel: &str, bundler: &str, beta: Option<&str>, manifest: &str, stale: bool) {
    let base = format!("~/{rel}");
    fx.file_mode(&format!("{base}/steam.sh"), "#!/bin/sh\n", 0o755);
    let u12 = fx.p(&format!("{base}/ubuntu12_32"));
    fx.mkdir(&u12);
    fx.file(&format!("{base}/package/{manifest}"), "\"ubuntu12\"\n{\n\t\"version\"\t\t\"1794536281\"\n}\n");
    if let Some(b) = beta {
        fx.file(&format!("{base}/package/beta"), format!("{b}\n"));
    }
    let ui = format!("{base}/steamui/");
    if bundler == "webpack" {
        fx.file(&format!("{ui}index.html"), "<!doctype html><html><head><title>SharedJSContext</title><script>var CLSTAMP=\"11229305\";</script><script defer=\"defer\" src=\"/libraries/libraries~00299a408.js\"></script><script defer=\"defer\" src=\"/library.js\"></script></head><body></body></html>");
        fx.file(
            &format!("{ui}library.js"),
            "(self.webpackChunksteamui=self.webpackChunksteamui||[]).push([[7],{}]);\n",
        );
        fx.file(&format!("{ui}sp.js"), "/* fixture */\n");
        fx.file(&format!("{ui}libraries/libraries~00299a408.js"), "/* fixture */\n");
        fx.file(&format!("{ui}1243.js"), "/* fixture */\n");
        fx.file(&format!("{ui}chunk~2dcc5aaf7.js"), "/* fixture */\n");
        fx.file(&format!("{ui}changelist.txt"), "11229305\n");
    } else {
        fx.file(&format!("{ui}index.html"), "<!doctype html><html><head><title>SharedJSContext</title><script>globalThis.CLSTAMP=\"11272995\";</script><link rel=\"modulepreload\" href=\"/chunk~f025431ab0.js\"><script type=\"module\" src=\"/library.js\"></script></head><body></body></html>");
        fx.file(
            &format!("{ui}library.js"),
            "const __vite__mapDeps=(i,m=__vite__mapDeps,d=(m.f||(m.f=[\"./chunk~5ad53110ba.js\"])))=>i.map(i=>d[i]);\n",
        );
        fx.file(&format!("{ui}chunk~f025431ab0.js"), "/* fixture */\n");
        fx.file(&format!("{ui}chunk~5ad53110ba.js"), "/* fixture */\n");
        fx.file(&format!("{ui}changelist.txt"), "11272995\n");
        if stale {
            fx.file(&format!("{ui}sp.js"), "/* left over */\n");
        }
    }
    fx.file(&format!("{base}/config/loginusers.vdf"), loginusers(""));
    fx.file(&format!("{base}/userdata/{ACCOUNT_ID}/config/localconfig.vdf"), "\"UserLocalConfigStore\"\n{\n}\n");
}

// ---------------------------------------------------------------------------------------------
// The fixtures
// ---------------------------------------------------------------------------------------------

/// Stock Steam Deck LCD, SteamOS 3.9 stable, Desktop Mode, Steam stable (Webpack).
pub fn deck_webpack() -> Fixture {
    let mut fx = Fixture::new("deck-webpack", "deck", "/home/deck", "zorblax-deck");
    fx.forbidden.push("zorblax-deck".into());
    dmi(&mut fx, "Valve", "Jupiter", "Jupiter", "F7A0131", "");
    kernel(
        &mut fx,
        "6.11.11-valve26-1-neptune-611-gb3afa9aa9ae7",
        "capability,landlock,lockdown,yama,bpf",
        10,
        None,
        None,
    );
    cpu(&mut fx, "AuthenticAMD", "AMD Custom APU 0405", 8, 15_990_000);
    gpu(&mut fx, "card0", "0x1002", "0x163f", "amdgpu");
    connector(&mut fx, "card0-eDP-1", "connected", &["800x1280", "800x1280"]);
    connector(&mut fx, "card0-DP-1", "disconnected", &[]);
    fx.file("/etc/os-release", "NAME=\"SteamOS\"\nPRETTY_NAME=\"SteamOS\"\nVERSION_CODENAME=holo\nID=steamos\nID_LIKE=arch\nVARIANT_ID=steamdeck\nVERSION_ID=3.9.2\nBUILD_ID=20261020.1\n");
    fx.file("/var/lib/steamos-branch", "stable\n");
    fx.file("/etc/pacman.conf", "[options]\nDBPath      = /usr/lib/holo/pacmandb/\n");
    pacman(
        &mut fx,
        "/usr/lib/holo/pacmandb",
        &[
            ("gamescope", "3.16.30.2-2"),
            ("steamos-manager", "26.4.1-1"),
            ("bubblewrap", "0.11.0-1"),
            ("steam-jupiter-stable", "1.0.0.85-1"),
            ("power-profiles-daemon", "0.23-1"),
        ],
    );
    fx.file_mode("/usr/bin/gamescope", b"\x7fELF fake 3.16.30.2 (gcc 14.2.1) fake\x00", 0o755);
    fx.file_mode("/usr/bin/steamos-manager", b"\x7fELF", 0o755);
    fx.file("/usr/lib/systemd/user/steamos-manager.service", "[Unit]\n");
    fx.file("/usr/share/steamos-manager/devices/steam-deck.toml", "[tdp_limit]\n");
    fx.file("/usr/share/steamos-manager/platform.toml", "[factory_reset]\n");
    fx.file_mode("/usr/lib/steamos/steam-short-session-tracker", "#!/bin/bash\n", 0o755);
    fx.file(
        "/usr/lib/systemd/user/steam-launcher.service",
        "[Service]\nExecStartPre=/usr/lib/steamos/steam-short-session-tracker --track-started\n",
    );
    fx.file("/usr/share/gamescope/scripts/00-gamescope/common/inspect.lua", "-- fixture\n");
    // A stale environment file from the last Game Mode session; its sockets are gone.
    let h = fx.hostname.clone();
    fx.file(
        "/run/user/1000/gamescope-environment",
        format!("DISPLAY=:0\nGAMESCOPE_WAYLAND_DISPLAY=gamescope-0\nHOME=/home/deck\nUSER=deck\nHOSTNAME={h}\nSTEAM_MULTIPLE_XWAYLANDS=1\nSTEAM_GAMESCOPE_HDR_SUPPORTED=1\nSOME_TOKEN=abcdef\n"),
    );
    steam_root(
        &mut fx,
        ".local/share/Steam",
        "webpack",
        None,
        "steam_client_steamdeck_stable_ubuntu12.manifest",
        false,
    );
    fx.link("~/.steam/steam", "../.local/share/Steam");
    fx.link("~/.steam/root", "/home/deck/.local/share/Steam");
    let sid = format!("-steamid={STEAMID}");
    processes(
        &mut fx,
        &[
            "systemd",
            "plasmashell",
            "kwin_wayland",
            "steam",
            "steamwebhelper",
            "steamwebhelper",
            "steamos-manager",
            "konsole",
        ],
        5000,
        Some(3600),
        Some(&[
            "/home/deck/.local/share/Steam/ubuntu12_64/steamwebhelper",
            &sid,
            "--type=renderer",
            "--no-sandbox",
            "--user-data-dir=/home/deck/x",
            "--enable-features=Foo,Bar",
        ]),
    );
    fx.file("/sys/class/power_supply/BAT1/type", "Battery\n");
    fx.file("/sys/class/power_supply/BAT1/status", "Discharging\n");
    fx.file("/sys/class/power_supply/BAT1/capacity", "76\n");
    fx.file("/sys/class/power_supply/BAT1/serial_number", "BATSERIAL-DO-NOT-READ\n");
    fx.forbidden.push("BATSERIAL-DO-NOT-READ".into());
    fx.file("/sys/class/power_supply/ACAD/type", "Mains\n");
    fx.file("/sys/class/power_supply/ACAD/online", "0\n");
    fx.file("/sys/class/power_supply/hid-controller-battery/type", "Battery\n");
    fx.file("/sys/class/power_supply/hid-controller-battery/scope", "Device\n");
    fx.file("/sys/class/hwmon/hwmon3/name", "amdgpu\n");
    fx.file("/sys/class/hwmon/hwmon3/power1_cap", "15000000\n");
    fx.file("/sys/class/hwmon/hwmon4/name", "steamdeck_hwmon\n");
    fx.file("/sys/class/hwmon/hwmon4/fan1_input", "2100\n");
    fx.file("/sys/class/drm/card0/device/power_dpm_force_performance_level", "auto\n");
    fx.file("/sys/class/drm/card0/device/pp_od_clk_voltage", "OD_SCLK:\n0: 200Mhz\n");
    fx.file("/sys/devices/system/cpu/cpufreq/policy0/scaling_driver", "amd-pstate-epp\n");
    fx.file("/sys/devices/system/cpu/cpufreq/policy0/energy_performance_preference", "balance_performance\n");
    fx.file("/sys/devices/system/cpu/amd_pstate/status", "active\n");
    fx.file(
        "/sys/fs/cgroup/user.slice/user-1000.slice/user@1000.service/cgroup.controllers",
        "cpuset cpu io memory pids\n",
    );
    fx.file("/sys/fs/cgroup/cgroup.controllers", "cpuset cpu io memory hugetlb pids rdma misc\n");
    tcp(&mut fx, &[], "tcp");
    units(
        &mut fx,
        &[
            ("graphical-session.target", ("loaded", "active", "active", "static")),
            ("gamescope-session.target", ("loaded", "inactive", "dead", "static")),
            ("steamos-manager.service", ("loaded", "active", "running", "enabled")),
            ("bathysphere-hostd.service", ("not-found", "inactive", "dead", "")),
        ],
        &[("power-profiles-daemon.service", ("loaded", "active", "running", "enabled"))],
        "",
    );
    // A property value with planted personal data, to prove the redaction net catches it.
    let leak = format!("\"{PERSONA} {MAC} {STEAMID} zorblax-deck\"");
    deck_som(&mut fx, Some(&leak));
    fx.bus = std::mem::take(&mut fx.bus).own(BusKind::System, "org.freedesktop.UPower.PowerProfiles").with_props(
        BusKind::System,
        "org.freedesktop.UPower.PowerProfiles",
        "org.freedesktop.UPower.PowerProfiles",
        &[("ActiveProfile", "\"power-saver\""), ("Profiles", "3 power-saver balanced performance")],
    );
    common_stubs(&mut fx, true);
    fx.expect = vec![
        ("/summary/profile", json!("deck-stock")),
        ("/steamui/bundler", json!("webpack")),
        ("/steamui/confidence", json!("high")),
        ("/steamui/clstamp", json!("11229305")),
        ("/summary/landlockAbi", json!(10)),
        ("/summary/tdpLimit1", json!(true)),
        ("/summary/mode", json!("desktop")),
        ("/gamescope/version", json!("3.16.30.2")),
        // §10.1: a dotted four-part number is a version only under a version key or in
        // device.packages, so the copies under other keys are redacted.
        ("/summary/gamescopeVersion", json!("[ip]")),
        ("/gamescope/packageVersion", json!("[ip]-2")),
        ("/summary/sandbox", json!("full")),
        ("/summary/debugFlag", json!(false)),
        ("/summary/port8080", json!("none")),
        ("/os/channel/value", json!("stable")),
        ("/os/family", json!("steamos")),
        ("/steam/clientBranch/value", json!("stable")),
        ("/steam/kind", json!("native")),
        ("/steam/root", json!("~/.local/share/Steam")),
        ("/steam/uptimeSeconds", json!(3600)),
        ("/gamescope/environmentFile/exists", json!(true)),
        ("/gamescope/environmentFile/waylandSocketLive", json!(false)),
        ("/gamescope/environmentFile/keys/GAMESCOPE_WAYLAND_DISPLAY", json!("gamescope-0")),
        ("/shortSessionTracker/restartWouldBeSafeNow", json!(true)),
        ("/shortSessionTracker/wiredIntoSteamLauncher", json!(true)),
        ("/services/powerProfilesDaemon/activeProfile", json!("power-saver")),
        ("/sandbox/cgroup/userManagerControllers", json!(["cpuset", "cpu", "io", "memory", "pids"])),
        ("/steam/webhelper/flags", json!(["--enable-features", "--no-sandbox", "--type=renderer"])),
        ("/summary/display", json!([1280, 800])),
    ];
    fx.expect_redacted = vec!["[persona]", "[mac]", "[steamid]", "[host]"];
    fx.expect_status = vec![
        ("K0", "pass"),
        ("HS2", "pass"),
        ("HS3", "pass"),
        ("K4", "pass"),
        ("K5", "pass"),
        ("L0-3", "pass"),
        ("G6", "na"),
    ];
    fx
}

/// Steam Deck OLED, SteamOS 3.9 beta, Game Mode, Steam client beta (Vite UI with a leftover
/// webpack file); gamescope's version comes from the binary.
pub fn deck_vite() -> Fixture {
    let mut fx = Fixture::new("deck-vite", "deck", "/home/deck", "steamdeck");
    dmi(&mut fx, "Valve", "Galileo", "Galileo", "F7G0110", "");
    kernel(&mut fx, "6.16.12-valve8-1-neptune-616", "capability,landlock,lockdown,yama,bpf", 10, None, None);
    cpu(&mut fx, "AuthenticAMD", "AMD Custom APU 0932", 8, 15_990_000);
    gpu(&mut fx, "card1", "0x1002", "0x1435", "amdgpu");
    connector(&mut fx, "card1-eDP-1", "connected", &["800x1280"]);
    fx.file(
        "/etc/os-release",
        "NAME=\"SteamOS\"\nID=steamos\nID_LIKE=arch\nVARIANT_ID=steamdeck\nVERSION_ID=3.9.3\nBUILD_ID=20261118.100\n",
    );
    fx.file("/var/lib/steamos-branch", "beta\n");
    fx.file("/etc/pacman.conf", "[options]\nDBPath = /usr/lib/holo/pacmandb/\n");
    pacman(&mut fx, "/usr/lib/holo/pacmandb", &[("steamos-manager", "26.4.1-1"), ("bubblewrap", "0.11.0-1")]);
    fx.file_mode(
        "/usr/bin/gamescope",
        b"\x7fELF\x00\x01junk gamescope version %s\x003.16.30.2 (gcc 14.2.1)\x00more",
        0o755,
    );
    fx.file_mode("/usr/lib/steamos/steam-short-session-tracker", "#!/bin/bash\n", 0o755);
    fx.file(
        "/usr/lib/systemd/user/steam-launcher.service",
        "ExecStopPost=/usr/lib/steamos/steam-short-session-tracker --track-stopped\n",
    );
    fx.file(
        "/run/user/1000/gamescope-environment",
        "DISPLAY=:0\nGAMESCOPE_WAYLAND_DISPLAY=gamescope-0\nENABLE_GAMESCOPE_WSI=1\n",
    );
    fx.sock("/run/user/1000/gamescope-0");
    fx.sock("/tmp/.X11-unix/X0");
    fx.vars.insert("DISPLAY".into(), ":0".into());
    fx.file("/tmp/steamos-short-session-tracker", "frog\n");
    fx.file("/tmp/steamos-short-session-start", "");
    fx.mkdir("~/dot-steam.bak.1790000000");
    steam_root(
        &mut fx,
        ".local/share/Steam",
        "vite",
        Some("steamdeck_publicbeta"),
        "steam_client_steamdeck_publicbeta_steamrt64.manifest",
        true,
    );
    processes(
        &mut fx,
        &["systemd", "gamescope-wl", "steam", "steamwebhelper", "mangoapp", "steamos-manager"],
        5000,
        Some(40),
        Some(&["steamwebhelper", "--type=gpu-process", "--in-process-gpu"]),
    );
    fx.file("/sys/class/power_supply/BAT1/type", "Battery\n");
    fx.file("/sys/class/power_supply/BAT1/status", "Charging\n");
    fx.file("/sys/class/power_supply/BAT1/capacity", "41\n");
    fx.file("/sys/class/power_supply/BAT1/charge_control_end_threshold", "80\n");
    tcp(&mut fx, &[], "tcp");
    units(
        &mut fx,
        &[
            ("gamescope-session.target", ("loaded", "active", "active", "static")),
            ("steam-launcher.service", ("loaded", "active", "running", "static")),
            ("steamos-manager.service", ("loaded", "active", "running", "enabled")),
        ],
        &[("steamos-manager.service", ("loaded", "active", "running", "enabled"))],
        "",
    );
    deck_som(&mut fx, None);
    common_stubs(&mut fx, true);
    fx.expect = vec![
        ("/summary/profile", json!("deck-stock")),
        ("/steamui/bundler", json!("vite")),
        ("/steamui/confidence", json!("high")),
        ("/steamui/otherBundlerFilesPresent", json!(true)),
        ("/steamui/clstamp", json!("11272995")),
        ("/summary/steamBranch", json!("steamdeck_publicbeta")),
        ("/os/channel/value", json!("beta")),
        ("/summary/mode", json!("game")),
        ("/gamescope/environmentFile/waylandSocketLive", json!(true)),
        ("/gamescope/environmentFile/xSocketLive", json!(true)),
        ("/gamescope/version", json!("3.16.30.2")),
        ("/gamescope/versionSource", json!("binary-strings")),
        ("/os/versionId", json!("3.9.3")),
        ("/shortSessionTracker/trackerLines", json!(1)),
        ("/shortSessionTracker/restartWouldBeSafeNow", json!(false)),
        ("/shortSessionTracker/repairBackups", json!(1)),
        ("/steam/uptimeSeconds", json!(40)),
        ("/steam/webhelper/flags", json!(["--in-process-gpu", "--type=gpu-process"])),
    ];
    fx.expect_notes = vec!["re-plan B7", "repaired itself before"];
    fx.expect_status = vec![("K5", "warn"), ("L0-1", "pass")];
    fx
}

fn oxp3_base(name: &'static str, user: &str) -> Fixture {
    let mut fx = Fixture::new(name, user, &format!("/home/{user}"), &format!("{user}-oxp3"));
    fx.forbidden.push(format!("{user}-oxp3"));
    fx.forbidden.push(user.to_owned());
    dmi(&mut fx, "ONE-NETBOOK", "ONEXPLAYER 3", "ONEXPLAYER 3", "5.09", "");
    kernel(&mut fx, "7.3.6-1-cachyos-deckify", "landlock,lockdown,yama,integrity,bpf", 11, Some("1"), None);
    cpu(&mut fx, "GenuineIntel", "Intel(R) Core(TM) Ultra X7 358H", 16, 31_700_000);
    gpu(&mut fx, "card1", "0x8086", "0xb0a0", "xe");
    connector(&mut fx, "card1-eDP-1", "connected", &["1920x1200", "1920x1080"]);
    fx.file("/etc/os-release", "NAME=\"CachyOS Linux\"\nPRETTY_NAME=\"CachyOS\"\nID=cachyos\nBUILD_ID=rolling\n");
    fx.mkdir("/usr/share/cachyos-handheld");
    fx.file("/etc/pacman.conf", "[options]\nHoldPkg = pacman glibc\n");
    fx.file_mode("/usr/bin/gamescope", b"\x7fELF", 0o755);
    fx.file_mode("/usr/lib/steamos/steam-short-session-tracker", "#!/bin/bash\n", 0o755);
    fx.file(
        "/usr/lib/systemd/user/steam-launcher.service",
        "ExecStartPre=/usr/lib/steamos/steam-short-session-tracker --track-started\n",
    );
    steam_root(
        &mut fx,
        ".local/share/Steam",
        "webpack",
        Some("steamdeck_stable"),
        "steam_client_steamdeck_stable_ubuntu12.manifest",
        false,
    );
    fx.link("~/.steam/steam", "../.local/share/Steam");
    let h = fx.home.clone();
    fx.link("~/.steam/root", &format!("{h}/.local/share/Steam"));
    let rapl = "/sys/class/powercap/intel-rapl:0/";
    fx.file(&format!("{rapl}name"), "package-0\n");
    fx.file(&format!("{rapl}enabled"), "1\n");
    fx.file_mode(&format!("{rapl}energy_uj"), format!("{ENERGY_SECRET}\n"), 0o400);
    for (i, (c, l)) in
        [("long_term", "25000000"), ("short_term", "52000000"), ("peak_power", "160000000")].iter().enumerate()
    {
        fx.file(&format!("{rapl}constraint_{i}_name"), format!("{c}\n"));
        fx.file_mode(&format!("{rapl}constraint_{i}_max_power_uw"), "0\n", 0o444);
        fx.file(&format!("{rapl}constraint_{i}_power_limit_uw"), format!("{l}\n"));
        fx.file(&format!("{rapl}constraint_{i}_time_window_us"), "27983872\n");
    }
    let mmio = "/sys/class/powercap/intel-rapl-mmio:0/";
    fx.file(&format!("{mmio}name"), "package-0\n");
    fx.file(&format!("{mmio}constraint_0_name"), "long_term\n");
    fx.file_mode(&format!("{mmio}constraint_0_power_limit_uw"), format!("{LIMIT_SECRET}\n"), 0o600);
    fx.file_mode(&format!("{mmio}energy_uj"), format!("{ENERGY_SECRET}\n"), 0o400);
    let freq = "/sys/class/drm/card1/device/tile0/gt0/freq0/";
    for (f, v) in [
        ("min_freq", "100"),
        ("max_freq", "2300"),
        ("rp0_freq", "2300"),
        ("rpn_freq", "100"),
        ("rpe_freq", "900"),
        ("rpa_freq", "1700"),
    ] {
        fx.file_mode(
            &format!("{freq}{f}"),
            format!("{v}\n"),
            if f == "min_freq" || f == "max_freq" { 0o644 } else { 0o444 },
        );
    }
    let c = "/sys/devices/system/cpu/";
    fx.file(&format!("{c}cpufreq/policy0/scaling_driver"), "intel_pstate\n");
    fx.file(&format!("{c}cpufreq/policy0/scaling_governor"), "powersave\n");
    fx.file(&format!("{c}cpufreq/policy0/energy_performance_preference"), "balance_performance\n");
    fx.file(
        &format!("{c}cpufreq/policy0/energy_performance_available_preferences"),
        "default performance balance_performance balance_power power\n",
    );
    fx.mkdir(&format!("{c}cpufreq/policy1"));
    fx.file(&format!("{c}intel_pstate/status"), "active\n");
    fx.file(&format!("{c}intel_pstate/no_turbo"), "0\n");
    fx.file(&format!("{c}smt/control"), "on\n");
    fx.file("/sys/class/platform-profile/platform-profile-0/name", "SoC Power Slider\n");
    fx.file("/sys/class/platform-profile/platform-profile-0/profile", "balanced\n");
    fx.file("/sys/module/processor_thermal_soc_slider/parameters/slider_balance", "3\n");
    fx.mkdir("/sys/module/oxp_ec");
    fx.file("/sys/class/hwmon/hwmon0/name", "acpitz\n");
    fx.file("/sys/class/hwmon/hwmon5/name", "coretemp\n");
    fx.file("/sys/class/hwmon/hwmon5/temp1_input", "48000\n");
    fx.file("/sys/class/power_supply/BAT0/type", "Battery\n");
    fx.file("/sys/class/power_supply/BAT0/status", "Full\n");
    fx.file("/sys/class/power_supply/BAT0/capacity", "100\n");
    fx.file("/sys/class/power_supply/ADP1/type", "Mains\n");
    fx.file("/sys/class/power_supply/ADP1/online", "1\n");
    fx.file("/sys/firmware/acpi/platform_profile", "balanced\n");
    fx.file("/sys/firmware/acpi/platform_profile_choices", "low-power balanced performance\n");
    common_stubs(&mut fx, true);
    fx
}

/// ONEXPLAYER 3, CachyOS Handheld, steamos-manager installed (no device profile), Decky installed.
pub fn oxp3_with_som() -> Fixture {
    let mut fx = oxp3_base("oxp3-som-decky", "featherfan");
    pacman(
        &mut fx,
        "/var/lib/pacman",
        &[
            ("gamescope", "3.17.0-1"),
            ("steamos-manager", "26.4.1-3"),
            ("inputplumber", "0.85.0-1"),
            ("bubblewrap", "0.13.1-1"),
            ("cachyos-handheld", "1.4.3-1"),
        ],
    );
    fx.file_mode("/usr/bin/steamos-manager", b"\x7fELF", 0o755);
    fx.file("/usr/lib/systemd/user/steamos-manager.service", "[Unit]\n");
    fx.file_mode("/usr/bin/inputplumber", b"\x7fELF", 0o755);
    fx.file(
        "/etc/steamos-manager/remotes.d/oxp3-tdp.toml",
        "[TdpLimit1]\nbus_name = \"local.oxp3.Tdp\"\nobject_path = \"/local/oxp3/Tdp\"\n",
    );
    fx.file_mode("~/homebrew/services/PluginLoader", b"\x7fELF", 0o755);
    fx.file("~/homebrew/services/.loader.version", "v3.3.1\n");
    fx.file("/etc/systemd/system/plugin_loader.service", "[Service]\nUser=root\n");
    fx.file(
        "~/homebrew/plugins/EnhancedGV/plugin.json",
        "{\"name\": \"EnhancedGV\", \"author\": \"Featherwolf\", \"flags\": []}\n",
    );
    fx.file("~/homebrew/plugins/OXP3Deck/plugin.json", "{\n  \"name\": \"OXP3Deck\",\n  \"flags\": [\"root\"]\n}\n");
    // Free-text plugin names that happen to contain personal data.
    fx.file("~/homebrew/plugins/theme/plugin.json", format!("{{\"name\": \"{PERSONA} theme for featherfan\"}}\n"));
    fx.file("~/homebrew/plugins/netinfo/plugin.json", format!("{{\"name\": \"Net {LAN_IP} {EMAIL}\"}}\n"));
    fx.file("~/.local/share/Steam/.cef-enable-remote-debugging", "");
    processes(
        &mut fx,
        &[
            "systemd",
            "plasmashell",
            "kwin_wayland",
            "steam",
            "steamwebhelper",
            "PluginLoader",
            "inputplumber",
            "steamos-manager",
        ],
        5000,
        Some(600),
        Some(&["steamwebhelper", "--remote-debugging-port=8080", "--remote-debugging-address=127.0.0.1"]),
    );
    tcp(&mut fx, &[("0100007F", "1F90"), ("0100007F", "0539")], "tcp");
    units(
        &mut fx,
        &[
            ("graphical-session.target", ("loaded", "active", "active", "static")),
            ("gamescope-session.target", ("loaded", "inactive", "dead", "static")),
            ("steamos-manager.service", ("loaded", "active", "running", "static")),
        ],
        &[
            ("inputplumber.service", ("loaded", "active", "running", "enabled")),
            ("plugin_loader.service", ("loaded", "active", "running", "enabled")),
        ],
        "",
    );
    som(
        &mut fx,
        &[
            ("com.steampowered.SteamOSManager1.Manager2", &[("property", "DeviceModel", "(ss)", "read")]),
            ("com.steampowered.SteamOSManager1.CpuBoost1", &[("property", "CpuBoostState", "u", "readwrite")]),
            ("com.steampowered.SteamOSManager1.CpuScaling1", &[("property", "CpuScalingGovernor", "s", "readwrite")]),
            ("com.steampowered.SteamOSManager1.CpuScheduler1", &[("property", "CpuScheduler", "s", "readwrite")]),
        ],
        &[("com.steampowered.SteamOSManager1.CpuScaling1", &[("CpuScalingGovernor", "\"powersave\"")])],
    );
    fx.bus = std::mem::take(&mut fx.bus).own(BusKind::System, "org.shadowblip.InputPlumber").own(BusKind::System, SOM);
    fx.bus.logind = Some(bathys_system::logind::LogindStatus {
        present: true,
        seat0_active: Some(bathys_system::logind::SessionInfo {
            id: "2".into(),
            uid: 1000,
            user_name: "featherfan".into(),
            remote: false,
            class: "user".into(),
            state: "active".into(),
            session_type: "wayland".into(),
            active: true,
        }),
        user_display: None,
        uid: 1000,
        provider_would_authorize: true,
    });
    fx.expect = vec![
        ("/summary/profile", json!("cachyos-oxp3")),
        ("/os/cachyosHandheld", json!(true)),
        ("/os/channel/value", json!("rolling")),
        ("/summary/landlockAbi", json!(11)),
        ("/summary/somRunning", json!("yes")),
        ("/summary/tdpLimit1", json!(false)),
        ("/steamosManager/remotes/0/interfaces", json!(["TdpLimit1"])),
        ("/steamosManager/remotes/0/loadedBySteamosManager", json!(true)),
        ("/steamosManager/remotes/0/mentionsTdpLimit1", json!(true)),
        ("/steamosManager/systemBusOwned", json!("yes")),
        ("/summary/decky", json!(true)),
        ("/decky/version", json!("v3.3.1")),
        ("/decky/pluginCount", json!(4)),
        ("/summary/debugFlagCreator", json!("decky")),
        ("/summary/port8080", json!("loopback")),
        ("/summary/bundler", json!("webpack")),
        ("/summary/steamBranch", json!("steamdeck_stable")),
        ("/services/inputplumber/busOwned", json!("yes")),
        ("/services/inputplumber/packageVersion", json!("0.85.0-1")),
        ("/gamescope/version", json!("3.17.0")),
        ("/sandbox/userns/unprivilegedUsernsClone", json!(1)),
        ("/power/rapl/0/energyUj/value", Value::Null),
        ("/power/rapl/0/energyUj/mode", json!("0400")),
        ("/power/rapl/0/constraints/0/name", json!("long_term")),
        ("/power/rapl/0/constraints/0/powerLimitUw/value", json!("25000000")),
        ("/power/rapl/1/constraints/0/powerLimitUw/value", Value::Null),
        ("/power/rapl/1/constraints/0/powerLimitUw/worldReadable", json!(false)),
        ("/power/gpuClocks/0/files/0/value", json!("100")),
        ("/power/cpufreq/policies", json!(2)),
        ("/power/platformProfile/current/value", json!("balanced")),
        ("/steam/webhelper/flags", json!(["--remote-debugging-address=loopback", "--remote-debugging-port=8080"])),
        ("/phaseH/oxpEc", json!(true)),
        ("/phaseH/platformProfiles/0/name", json!("SoC Power Slider")),
        ("/phaseH/smtControl/value", json!("on")),
        ("/phaseH/id/groups", json!(["video", "user-group"])),
        ("/phaseH/logind/seat0Active/isThisUser", json!(true)),
        ("/summary/display", json!([1920, 1200])),
    ];
    fx.expect_redacted = vec!["[persona]", "[user]", "[ip]", "[email]"];
    fx.expect_notes =
        vec!["OXP3Deck pauses its own TDP control", "Decky's EnhancedGV is installed", "over SSH while Game Mode"];
    fx.expect_status = vec![("K4", "pass"), ("H3", "pass"), ("G6", "pass"), ("G5", "pass"), ("K3", "pass")];
    fx
}

/// ONEXPLAYER 3 without steamos-manager; Decky removed but its folder and flag remain.
pub fn oxp3_without_som() -> Fixture {
    let mut fx = oxp3_base("oxp3-nosom", "wolfowner");
    pacman(
        &mut fx,
        "/var/lib/pacman",
        &[("gamescope", "3.17.0-1"), ("bubblewrap", "0.13.1-1"), ("cachyos-handheld", "1.4.3-1")],
    );
    fx.mkdir("~/homebrew/plugins");
    fx.file("~/homebrew/settings/loader.json", "{}\n");
    // Plugin folders left behind do not run without Decky, so no B10 note may be raised.
    fx.file("~/homebrew/plugins/OXP3Deck/plugin.json", "{\"name\": \"OXP3Deck\"}\n");
    fx.file("~/homebrew/plugins/EnhancedGV/plugin.json", "{\"name\": \"EnhancedGV\"}\n");
    fx.file(
        "/etc/steamos-manager/remotes.d/oxp3-tdp.toml",
        "[TdpLimit1]\nbus_name = \"local.oxp3.Tdp\"\nobject_path = \"/x\"\n",
    );
    fx.file("~/.local/share/Steam/.cef-enable-remote-debugging", "");
    processes(&mut fx, &["systemd", "plasmashell", "kwin_wayland", "steam", "steamwebhelper"], 5000, Some(120), None);
    tcp(&mut fx, &[("00000000", "1F90")], "tcp");
    tcp(&mut fx, &[], "tcp6");
    units(
        &mut fx,
        &[
            ("gamescope-session.target", ("loaded", "inactive", "dead", "static")),
            ("steamos-manager.service", ("not-found", "inactive", "dead", "")),
        ],
        &[
            ("steamos-manager.service", ("not-found", "inactive", "dead", "")),
            ("plugin_loader.service", ("not-found", "inactive", "dead", "")),
        ],
        "",
    );
    fx.bus.logind = None;
    fx.expect = vec![
        ("/summary/profile", json!("cachyos-oxp3")),
        ("/steamosManager/binary", json!(false)),
        ("/steamosManager/sessionBusOwned", json!("no")),
        ("/summary/somRunning", json!("no")),
        ("/summary/decky", json!(false)),
        ("/decky/leftoverFolder", json!(true)),
        ("/summary/debugFlagCreator", json!("decky-leftover")),
        ("/summary/port8080", json!("any")),
        ("/ports/source", json!("proc")),
    ];
    fx.expect_notes =
        vec!["although Decky was removed", "listens beyond this device", "steamos-manager is not installed"];
    fx.forbid_notes = vec!["re-plan B10"];
    // Both buses are up but nothing owns org.freedesktop.login1: H3 is not this device's answer.
    fx.expect_status = vec![("K4", "fail"), ("L0-1", "na"), ("H3", "na")];
    fx
}

/// ASUS ROG Ally on Bazzite (deck image), Flatpak Steam, hhd, SELinux.
pub fn bazzite_ally() -> Fixture {
    let mut fx = Fixture::new("bazzite-ally", "allyuser", "/var/home/allyuser", "ally-of-zorblax");
    fx.forbidden.push("ally-of-zorblax".into());
    fx.forbidden.push("allyuser".into());
    dmi(&mut fx, "ASUSTeK COMPUTER INC.", "ROG Ally RC71L_RC71L", "RC71L", "RC71L.341", "ROG Ally");
    kernel(&mut fx, "6.17.7-ba14.fc43.x86_64", "lockdown,capability,landlock,yama,selinux,bpf,ima", 6, None, Some("1"));
    cpu(&mut fx, "AuthenticAMD", "AMD Ryzen Z1 Extreme", 16, 15_800_000);
    gpu(&mut fx, "card1", "0x1002", "0x15bf", "amdgpu");
    connector(&mut fx, "card1-eDP-1", "connected", &["1920x1080"]);
    fx.file("/usr/lib/os-release", "NAME=\"Bazzite\"\nPRETTY_NAME=\"Bazzite 43 (FROM Fedora Kinoite)\"\nID=bazzite\nID_LIKE=\"fedora\"\nVERSION_ID=\"43\"\nVARIANT=\"Deck (Desktop)\"\nVARIANT_ID=bazzite-deck\nIMAGE_ID=\"bazzite-deck\"\nIMAGE_VERSION=\"43.20261115\"\n");
    fx.file(
        "/usr/share/ublue-os/image-info.json",
        "{\n  \"image-name\": \"bazzite-deck\",\n  \"image-tag\": \"stable\",\n  \"fedora-version\": \"43\"\n}\n",
    );
    fx.file_mode("/usr/bin/gamescope", b"\x7fELF", 0o755);
    fx.file_mode("/usr/bin/hhd", "#!/usr/bin/python3\n", 0o755);
    fx.file_mode("/usr/bin/steamos-manager", b"\x7fELF", 0o755);
    fx.mkdir("/var/lib/flatpak/app/com.valvesoftware.Steam");
    steam_root(
        &mut fx,
        ".var/app/com.valvesoftware.Steam/data/Steam",
        "webpack",
        None,
        "steam_client_steamdeck_stable_ubuntu12.manifest",
        false,
    );
    processes(&mut fx, &["systemd", "plasmashell", "kwin_wayland", "hhd", "steam"], 5000, Some(200), None);
    fx.file("/sys/class/hwmon/hwmon2/name", "asus\n");
    units(
        &mut fx,
        &[("gamescope-session.target", ("loaded", "inactive", "dead", "static"))],
        &[
            ("tuned-ppd.service", ("loaded", "active", "running", "enabled")),
            ("steamos-manager.service", ("loaded", "active", "running", "enabled")),
        ],
        "hhd@allyuser.service loaded active running Handheld Daemon\n",
    );
    fx.file("/usr/lib/sysimage/rpm/rpmdb.sqlite", "");
    fx.rule("rpm -q --qf %{VERSION}-%{RELEASE} gamescope", 0, "3.16.4-104.bazzite");
    fx.rule("rpm -q --qf %{VERSION}-%{RELEASE} hhd", 0, "3.18.2-1.fc43");
    fx.rule("rpm -q --qf %{VERSION}-%{RELEASE} tuned-ppd", 0, "2.26.0-1.fc43");
    fx.rule("rpm -q --qf %{VERSION}-%{RELEASE} steamos-manager", 0, "26.4.1-1.fc43");
    fx.rule("rpm -q", 1, "package is not installed\n");
    som(
        &mut fx,
        &[
            (
                "com.steampowered.SteamOSManager1.TdpLimit1",
                &[("property", "TdpLimit", "u", "readwrite"), ("method", "Reset", "", "")],
            ),
            ("com.steampowered.SteamOSManager1.TestLeak1", &[("property", "Where", "s", "read")]),
        ],
        &[("com.steampowered.SteamOSManager1.TestLeak1", &[("Where", &format!("\"{IPV6} {UUID} {EMAIL}\""))])],
    );
    fx.bus = std::mem::take(&mut fx.bus).own(BusKind::System, "org.freedesktop.UPower.PowerProfiles").with_props(
        BusKind::System,
        "org.freedesktop.UPower.PowerProfiles",
        "org.freedesktop.UPower.PowerProfiles",
        &[("ActiveProfile", "\"balanced\"")],
    );
    fx.expect = vec![
        ("/summary/profile", json!("bazzite")),
        ("/os/family", json!("bazzite")),
        ("/os/channel/value", json!("stable")),
        ("/os/variantId", json!("bazzite-deck")),
        ("/sandbox/selinux/present", json!(true)),
        ("/sandbox/selinux/enforce", json!(1)),
        ("/sandbox/landlock/abi", json!(6)),
        ("/services/handheldDaemon/instanceUnits", json!(["hhd@<user>.service active"])),
        ("/services/handheldDaemon/packageVersion", json!("3.18.2-1.fc43")),
        ("/services/powerProfilesDaemon/activeProfile", json!("balanced")),
        ("/steam/kind", json!("flatpak")),
        ("/steam/flatpakAppInstalled", json!(true)),
        ("/summary/tdpLimit1", json!(true)),
        ("/steamosManager/interfaces/0/methods", json!(["Reset"])),
        ("/gamescope/version", json!("3.16.4")),
        ("/summary/bundler", json!("webpack")),
    ];
    fx.expect_redacted = vec!["[ip]", "[uuid]", "[email]"];
    fx.expect_status = vec![("HS4", "warn")];
    fx
}

/// `deck_webpack` with a home folder whose path has spaces, quotes and non-ASCII letters, a
/// non-ASCII user and persona, Decky plugin folders that carry the persona, and a symlink loop.
pub fn odd_home() -> Fixture {
    let base = deck_webpack();
    let (old_home, user, home) = ("/home/deck", "j\u{fc}rgen", "/home/j\u{fc}rgen's \"deck\" files");
    let mv = |p: &str| {
        if p == old_home || p.starts_with(&format!("{old_home}/")) {
            format!("{home}{}", &p[old_home.len()..])
        } else {
            p.to_owned()
        }
    };
    let mut fx = Fixture::new("odd-home", user, home, "zorblax-deck");
    fx.files = base.files.iter().map(|(p, d, m)| (mv(p), d.clone(), *m)).collect();
    fx.links = base.links.iter().map(|(p, t)| (mv(p), mv(t))).collect();
    fx.dirs = base.dirs.iter().map(|d| mv(d)).collect();
    fx.runner = base.runner;
    fx.bus = base.bus;
    fx.landlock = base.landlock;
    fx.expect = base.expect.clone();
    fx.expect_redacted = base.expect_redacted.clone();
    fx.forbidden = base.forbidden.clone();
    fx.forbidden.extend([
        user.to_owned(),
        "j??rgen".into(),
        "deck\\\" files".into(),
        "deck\" files".into(),
        PERSONA_U.into(),
        "Z??rblax".into(),
        "??nicode".into(),
        "Z?rblax".into(),
        STEAMID_U.into(),
        "second_acct".into(),
    ]);
    let extra = format!("\t\"{STEAMID_U}\"\n\t{{\n\t\t\"AccountName\"\t\t\"second_acct\"\n\t\t\"PersonaName\"\t\t\"{PERSONA_U}\"\n\t}}\n");
    fx.file("~/.local/share/Steam/config/loginusers.vdf", loginusers(&extra));
    fx.file("~/homebrew/plugins/theme/plugin.json", format!("{{\"name\": \"{PERSONA_U} theme\"}}\n"));
    fx.file("~/homebrew/plugins/who/plugin.json", format!("{{\"name\": \"made by {user}\"}}\n"));
    fx.link("~/.var/app/com.valvesoftware.Steam/data/Steam", "Steam");
    fx.expect.push(("/steam/installs/1/linkTarget", json!("../.local/share/Steam")));
    fx.expect.push(("/steam/installs/2/linkTarget", json!("~/.local/share/Steam")));
    fx.expect.push(("/steam/installs/3/linkTarget", json!("Steam")));
    fx.expect.push(("/steam/installs/3/looksLikeSteam", json!(false)));
    fx.expect.push(("/decky/pluginCount", json!(2)));
    fx.expect_status = vec![("K0", "pass"), ("K3", "pass")];
    fx
}

pub fn all() -> Vec<Fixture> {
    vec![deck_webpack(), deck_vite(), oxp3_with_som(), oxp3_without_som(), bazzite_ally(), odd_home()]
}

/// Every regular file below `dir` with its bytes.
pub fn snapshot(dir: &Path) -> BTreeMap<PathBuf, (u64, Option<std::time::SystemTime>)> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
            if m.is_dir() {
                stack.push(p.clone());
            }
            out.insert(p, (m.len(), m.modified().ok()));
        }
    }
    out
}
