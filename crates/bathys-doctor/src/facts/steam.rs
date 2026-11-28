// SPDX-License-Identifier: GPL-2.0-or-later
//! Steam's installs and interface files, Decky Loader, the debug switch and local listeners, and
//! the short-session tracker.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::host::{scan, unit_active, webhelper_flags};
use super::Ctx;
use crate::fsx::{self, first_line, read_small, safe_token};

const INSTALLS: &[(&str, &str)] = &[
    ("native", ".local/share/Steam"),
    ("native", ".steam/steam"),
    ("native", ".steam/root"),
    ("flatpak", ".var/app/com.valvesoftware.Steam/data/Steam"),
    ("flatpak", ".var/app/com.valvesoftware.Steam/.local/share/Steam"),
];

fn looks_like_steam(d: &Path) -> bool {
    d.is_dir()
        && (d.join("steam.sh").exists()
            || d.join("ubuntu12_32").is_dir()
            || d.join("steamui").is_dir()
            || d.join("package").is_dir())
}

/// The first Steam root found (real path).
pub(crate) fn steam_root_real(c: &Ctx<'_>) -> Option<(PathBuf, &'static str)> {
    for (kind, rel) in INSTALLS {
        let p = c.env.h(rel);
        let real = match std::fs::read_link(&p) {
            Ok(t) if t.is_absolute() => c.env.p(&t),
            Ok(t) => p.parent().map(|d| d.join(&t)).unwrap_or(t),
            Err(_) => p.clone(),
        };
        if looks_like_steam(&real) {
            return Some((real, kind));
        }
    }
    None
}

pub(crate) fn steam(c: &mut Ctx<'_>) {
    scan(c);
    let env = c.env;
    let mut installs = Vec::new();
    let mut root: Option<(PathBuf, &str)> = None;
    for (kind, rel) in INSTALLS {
        let p = env.h(rel);
        if !p.exists() && p.symlink_metadata().is_err() {
            continue;
        }
        let link = std::fs::read_link(&p).ok();
        let real = match &link {
            Some(t) if t.is_absolute() => env.p(t),
            Some(t) => p.parent().map(|d| d.join(t)).unwrap_or_else(|| t.clone()),
            None => p.clone(),
        };
        let ok = looks_like_steam(&real);
        if ok && root.is_none() {
            root = Some((real.clone(), kind));
        }
        installs.push(json!({"kind": kind, "path": format!("~/{rel}"), "symlink": link.is_some(),
                             "linkTarget": link.map(|t| env.tilde(&t)), "looksLikeSteam": ok}));
    }
    let flatpak = env.p("/var/lib/flatpak/app/com.valvesoftware.Steam").is_dir()
        || env.h(".local/share/flatpak/app/com.valvesoftware.Steam").is_dir();
    let (mut branch, mut branch_src, mut manifests) = (None, None, Vec::new());
    let mut client_version = None;
    if let Some((r, _)) = &root {
        if r.join("package/beta").is_file() {
            branch = Some(
                first_line(&r.join("package/beta"))
                    .and_then(|v| safe_token(&v))
                    .unwrap_or_else(|| "unrecognised".into()),
            );
            branch_src = Some("package/beta");
        } else {
            branch = Some("stable".into());
            branch_src = Some("no package/beta file");
        }
        for f in fsx::list_dir(&r.join("package")) {
            if !(f.starts_with("steam_client_") && f.ends_with(".manifest")) {
                continue;
            }
            let v = read_small(&r.join("package").join(&f), 4 << 20).and_then(|t| {
                t.lines().find_map(|l| {
                    let l = l.trim();
                    let rest = l.strip_prefix("\"version\"")?.trim().strip_prefix('"')?;
                    let num: String = rest.chars().take_while(char::is_ascii_digit).collect();
                    (!num.is_empty() && num.len() <= 20).then_some(num)
                })
            });
            if client_version.is_none() {
                client_version = v.clone();
            }
            manifests.push(json!({"file": f, "version": v}));
        }
    }
    let flags = webhelper_flags(&env.p("/proc"), &c.procs.webhelper_pids);
    let root_l = root.as_ref().map(|(r, _)| env.tilde(&env.logical(r)));
    let s = &mut c.f.s;
    s.steam_root = root_l.clone();
    s.steam_kind = root.as_ref().map(|(_, k)| (*k).to_owned());
    s.steam_branch = branch.clone();
    s.steam_client_version = client_version;
    c.f.data.insert(
        "steam".into(),
        json!({"installs": installs, "flatpakAppInstalled": flatpak, "kind": root.as_ref().map(|r| r.1), "root": root_l,
               "clientManifests": manifests, "clientBranch": {"value": branch, "source": branch_src},
               "running": c.f.s.steam_running, "uptimeSeconds": c.f.s.steam_uptime,
               "webhelper": {"processes": c.procs.n("steamwebhelper"), "flags": flags}}),
    );
}

/// Which bundler built Steam's interface (Webpack or Vite), from `steamui/`.
pub(crate) fn steamui(c: &mut Ctx<'_>) {
    let mut ev: Vec<String> = Vec::new();
    let (mut sv, mut sw, mut wv, mut ww) = (0, 0, 0, 0);
    let mut clstamp = None;
    let mut present = false;
    if let Some((r, _)) = steam_root_real(c) {
        let ui = r.join("steamui");
        if ui.is_dir() {
            present = true;
            let idx = ui.join("index.html");
            // Steam's own files are a few kB (index.html) and a few MB (library.js). Larger
            // files, or anything that is not a regular file, are not read at all.
            match read_small(&idx, 1 << 20) {
                Some(t) => {
                    for (needle, vite, what) in [
                        ("globalThis.CLSTAMP", true, "vite: index.html sets globalThis.CLSTAMP"),
                        ("type=\"module\"", true, "vite: index.html loads its scripts as ES modules (type=module)"),
                        ("modulepreload", true, "vite: index.html has modulepreload links"),
                        ("libraries~", false, "webpack: index.html loads a libraries~ bundle"),
                    ] {
                        if t.contains(needle) {
                            if vite {
                                sv += 1;
                            } else {
                                sw += 1;
                            }
                            ev.push(what.into());
                        }
                    }
                    if t.split("var").skip(1).any(|r| r.trim_start().starts_with("CLSTAMP")) {
                        sw += 1;
                        ev.push("webpack: index.html sets var CLSTAMP".into());
                    }
                    clstamp = t.find("CLSTAMP").and_then(|i| {
                        let rest = t[i + 7..].trim_start().strip_prefix('=')?.trim_start().strip_prefix('"')?;
                        let n: String = rest.chars().take_while(char::is_ascii_digit).collect();
                        (!n.is_empty() && n.len() <= 12 && rest[n.len()..].starts_with('"')).then_some(n)
                    });
                }
                None if idx.exists() || idx.symlink_metadata().is_ok() => {
                    ev.push("index.html not read (not a regular readable file, or larger than 1 MiB)".into())
                }
                None => ev.push("index.html missing".into()),
            }
            let lib = ui.join("library.js");
            match fsx::read_bytes(&lib, 64 << 20) {
                Some(b) => {
                    let has = |n: &[u8]| b.windows(n.len()).any(|w| w == n);
                    if has(b"__vite__mapDeps") {
                        sv += 1;
                        ev.push("vite: library.js defines __vite__mapDeps".into());
                    }
                    if has(b"webpackChunksteamui") {
                        sw += 1;
                        ev.push("webpack: library.js uses webpackChunksteamui".into());
                    }
                }
                None if lib.exists() || lib.symlink_metadata().is_ok() => {
                    ev.push("library.js not read (not a regular readable file, or larger than 64 MiB)".into())
                }
                None => {}
            }
            if clstamp.is_none() {
                clstamp = first_line(&ui.join("changelist.txt"))
                    .filter(|v| v.len() <= 12 && v.bytes().all(|b| b.is_ascii_digit()));
            }
            // File-name evidence is weaker: Steam may leave files of an older build behind.
            if ui.join("sp.js").is_file() {
                ww += 1;
                ev.push("webpack (weak): sp.js present".into());
            }
            if ui.join("libraries").is_dir() {
                ww += 1;
                ev.push("webpack (weak): libraries/ folder present".into());
            }
            let names = fsx::list_dir(&ui);
            let numbered = names
                .iter()
                .filter(|n| {
                    n.strip_suffix(".js").is_some_and(|b| !b.is_empty() && b.bytes().all(|x| x.is_ascii_digit()))
                })
                .count();
            if numbered > 0 {
                ww += 1;
                ev.push(format!("webpack (weak): {numbered} numbered chunk files"));
            }
            let ids: Vec<usize> = names
                .iter()
                .filter_map(|n| n.strip_prefix("chunk~").and_then(|x| x.strip_suffix(".js")).map(str::len))
                .collect();
            let c10 = ids.iter().filter(|l| **l == 10).count();
            let c9 = ids.iter().filter(|l| **l == 9).count();
            if c10 > 0 {
                wv += 1;
                ev.push(format!("vite (weak): {c10} chunk~ files with 10-character ids"));
            }
            if c9 > 0 {
                ww += 1;
                ev.push(format!("webpack (weak): {c9} chunk~ files with 9-character ids"));
            }
        }
    }
    let (bundler, conf) = if sv > 0 && sw == 0 {
        ("vite", if sv >= 2 { "high" } else { "medium" })
    } else if sw > 0 && sv == 0 {
        ("webpack", if sw >= 2 { "high" } else { "medium" })
    } else if sw > 0 && sv > 0 {
        ("mixed", "low")
    } else if wv > ww {
        ("vite", "low")
    } else if ww > wv {
        ("webpack", "low")
    } else {
        ("unknown", "none")
    };
    let stale = (bundler == "vite" && ww > 0) || (bundler == "webpack" && wv > 0);
    c.f.s.bundler = bundler.into();
    c.f.s.bundler_confidence = conf.into();
    c.f.s.clstamp = clstamp.clone();
    c.f.data.insert("steamui".into(), json!({"present": present, "clstamp": clstamp, "bundler": bundler, "confidence": conf, "evidence": ev, "otherBundlerFilesPresent": stale}));
}

pub(crate) fn decky(c: &mut Ctx<'_>) {
    let env = c.env;
    let mut ev = Vec::new();
    if env.h("homebrew/services/PluginLoader").is_file() {
        ev.push("~/homebrew/services/PluginLoader exists".to_owned());
    }
    if env.p("/etc/systemd/system/plugin_loader.service").is_file() {
        ev.push("/etc/systemd/system/plugin_loader.service exists".into());
    }
    if env.p(env.config_home().join("systemd/user/plugin_loader.service")).is_file() {
        ev.push("~/.config/systemd/user/plugin_loader.service exists".into());
    }
    let installed = !ev.is_empty();
    let leftover = !installed && env.h("homebrew").is_dir();
    let version = read_small(&env.h("homebrew/services/.loader.version"), 65536)
        .and_then(|t| t.lines().next().and_then(safe_token));
    let dir = env.h("homebrew/plugins");
    let mut plugins = Vec::new();
    let mut count = 0;
    let readable = if dir.is_dir() { Some(std::fs::read_dir(&dir).is_ok()) } else { None };
    for d in fsx::list_dir(&dir) {
        let p = dir.join(&d);
        if !p.is_dir() {
            continue;
        }
        count += 1;
        if plugins.len() >= 64 {
            continue;
        }
        let name = read_small(&p.join("plugin.json"), 1 << 20)
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v["name"].as_str().map(str::to_owned))
            .unwrap_or(d.clone());
        let name: String =
            name.chars().take(64).map(|ch| if ch.is_ascii_graphic() || ch == ' ' { ch } else { '?' }).collect();
        plugins.push(name);
    }
    let s = &mut c.f.s;
    s.decky = installed;
    s.decky_leftover = leftover;
    s.decky_plugins = plugins.clone();
    c.f.data.insert(
        "decky".into(),
        json!({"installed": installed, "leftoverFolder": leftover, "evidence": ev,
               "systemUnitActive": unit_active(&c.f.s, "system", "plugin_loader.service"),
               "userUnitActive": unit_active(&c.f.s, "user", "plugin_loader.service"),
               "processes": c.procs.n("deckyPluginLoader"), "version": version, "pluginsFolderReadable": readable,
               "pluginCount": count, "plugins": plugins}),
    );
}

/// A listener in the kernel's socket table.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Listener {
    /// Port.
    pub port: u16,
    /// `ipv4` or `ipv6`.
    pub family: &'static str,
    /// `loopback`, `any` or `other`.
    pub bind: &'static str,
    /// Socket inode.
    pub inode: u64,
}

/// Listening TCP sockets on `ports` from `/proc/net/tcp{,6}` text.
pub fn listeners(tcp: Option<&str>, tcp6: Option<&str>, ports: &[u16]) -> Vec<Listener> {
    let mut out = Vec::new();
    for (text, fam) in [(tcp, "ipv4"), (tcp6, "ipv6")] {
        let Some(t) = text else { continue };
        for l in t.lines().skip(1) {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 10 || f[3] != "0A" {
                continue;
            }
            let Some((addr, port)) = f[1].split_once(':') else { continue };
            let Ok(port) = u16::from_str_radix(port, 16) else { continue };
            if !ports.contains(&port) {
                continue;
            }
            let a = addr.to_ascii_uppercase();
            let bind = if fam == "ipv4" {
                if a == "00000000" {
                    "any"
                } else if a.len() == 8 && &a[6..8] == "7F" {
                    "loopback"
                } else {
                    "other"
                }
            } else if a.bytes().all(|b| b == b'0') {
                "any"
            } else if a == "00000000000000000000000001000000" || a == "0000000000000000FFFF00000100007F" {
                "loopback"
            } else {
                "other"
            };
            out.push(Listener { port, family: fam, bind, inode: f[9].parse().unwrap_or(0) });
        }
    }
    out.sort();
    out.dedup_by(|a, b| a.port == b.port && a.family == b.family && a.bind == b.bind);
    out
}

pub(crate) fn debugflag(c: &mut Ctx<'_>) {
    let env = c.env;
    let mut locs = Vec::new();
    let mut any = false;
    for (kind, rel) in [
        ("native", ".steam/steam"),
        ("native", ".local/share/Steam"),
        ("flatpak", ".var/app/com.valvesoftware.Steam/data/Steam"),
    ] {
        let rel = format!("{rel}/.cef-enable-remote-debugging");
        let f = env.h(&rel);
        let e = f.exists();
        any |= e;
        locs.push(json!({"kind": kind, "path": format!("~/{rel}"), "exists": e, "ageDays": if e { fsx::age_seconds(&f).map(|a| a / 86400) } else { None }}));
    }
    let record = env.p(env.state_home().join("bathysphere/steam/debug-flag.json")).is_file();
    let creator = if !any {
        "none"
    } else if c.f.s.decky {
        "decky"
    } else if record {
        "bathysphere"
    } else if c.f.s.decky_leftover {
        "decky-leftover"
    } else {
        "unknown"
    };
    // Listening TCP sockets on the ports that matter, from the kernel's table. No connection is
    // made. 8080: Steam's debug port; 8081: SteamOS's remote-debug forward; 1337: Decky;
    // 33771: Bathysphere's own web UI port (bound only while the web UI is on).
    let tcp = read_small(&env.p("/proc/net/tcp"), 16 << 20);
    let tcp6 = read_small(&env.p("/proc/net/tcp6"), 16 << 20);
    let source = if tcp.is_some() || tcp6.is_some() { "proc" } else { "none" };
    let ls = listeners(tcp.as_deref(), tcp6.as_deref(), &[8080, 8081, 1337, 33771]);
    let mut p8080 = if source == "none" { "unknown" } else { "none" };
    for l in ls.iter().filter(|l| l.port == 8080) {
        if l.bind != "loopback" {
            p8080 = l.bind;
        } else if p8080 == "none" {
            p8080 = "loopback";
        }
    }
    c.f.s.debug_flag = any;
    c.f.s.debug_flag_creator = creator.into();
    c.f.s.port8080 = p8080.into();
    c.f.data
        .insert("debugFlag".into(), json!({"locations": locs, "bathysphereRecord": record, "likelyCreator": creator}));
    c.f.data.insert(
        "ports".into(),
        json!({"source": source, "listeners": ls.iter().map(|l| json!({"port": l.port, "family": l.family, "bind": l.bind})).collect::<Vec<_>>(), "port8080": p8080}),
    );
}

pub(crate) fn tracker(c: &mut Ctx<'_>) {
    let env = c.env;
    let f = env.p("/tmp/steamos-short-session-tracker");
    let exists = f.is_file();
    let lines = if exists { read_small(&f, 65536).map(|t| t.lines().count() as u64) } else { Some(0) };
    let start = env.p("/tmp/steamos-short-session-start");
    let start_age = if start.is_file() { fsx::age_seconds(&start) } else { None };
    let script = env.p("/usr/lib/steamos/steam-short-session-tracker").is_file();
    let wired =
        fsx::contains(&env.p("/usr/lib/systemd/user/steam-launcher.service"), b"steam-short-session-tracker", 1 << 20)
            .unwrap_or(false);
    let inhibit = env.p(env.config_home().join("inhibit-short-session-tracker")).exists();
    let backups = fsx::list_dir(&env.p(&env.home)).iter().filter(|n| n.starts_with("dot-steam.bak.")).count() as u64;
    let safe = match (c.f.s.steam_running, c.f.s.steam_uptime) {
        // The tracker times a session from the start file's mtime, so that clock must agree too.
        (true, Some(up)) => Some(up >= 90 && lines == Some(0) && start_age.is_none_or(|a| a >= 90)),
        _ => None,
    };
    let s = &mut c.f.s;
    s.tracker_lines = lines;
    s.tracker_backups = backups;
    s.restart_safe = safe;
    c.f.data.insert(
        "shortSessionTracker".into(),
        json!({"trackerScript": script, "wiredIntoSteamLauncher": wired, "trackerFileExists": exists, "trackerLines": lines,
               "startFileExists": start.is_file(), "startFileAgeSeconds": start_age, "inhibitFileExists": inhibit,
               "repairBackups": backups, "restartWouldBeSafeNow": safe}),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_table() {
        let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 40000 1\n\
   1: 00000000:0539 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 40001 1\n\
   9: 0100007F:1F90 0100007F:D431 01 00000000:00000000 00:00000000 00000000  1000        0 49999 1\n";
        let l = listeners(Some(tcp), None, &[8080, 1337]);
        assert_eq!(l.len(), 2);
        assert_eq!((l[1].port, l[1].bind, l[1].inode), (8080, "loopback", 40000));
        assert_eq!((l[0].port, l[0].bind), (1337, "any"));
    }
}
