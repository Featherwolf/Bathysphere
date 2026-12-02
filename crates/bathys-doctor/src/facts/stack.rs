// SPDX-License-Identifier: GPL-2.0-or-later
//! gamescope, SteamOS Manager and the input and power services.

use std::path::PathBuf;

use serde_json::{json, Value};

use super::host::{pkgver, unit_active};
use super::Ctx;
use crate::bus::{parse_introspection, BusKind};
use crate::env::Env;
use crate::fsx::{self, read_bytes, read_small, safe_token};

/// The gamescope session's environment file (logical path), where bathys-proto's
/// [`bathys_proto::paths::Paths::gamescope_environment_file`] puts it for this user's runtime
/// directory (§2); `None` without one.
pub fn gamescope_environment_file(env: &Env) -> Option<PathBuf> {
    let rt = env.runtime_dir.clone()?;
    let home = env.home.clone();
    let paths = bathys_proto::paths::Paths::from_vars(|k| match k {
        "HOME" => Some(home.clone().into_os_string()),
        "XDG_RUNTIME_DIR" => Some(rt.clone().into_os_string()),
        _ => None,
    })
    .ok()?;
    Some(paths.gamescope_environment_file())
}

/// Keys taken from `%t/gamescope-environment` (display names and Steam feature flags only).
pub const GAMESCOPE_ENV_KEYS: &[&str] = &[
    "DISPLAY",
    "GAMESCOPE_WAYLAND_DISPLAY",
    "XDG_SESSION_TYPE",
    "XDG_CURRENT_DESKTOP",
    "ENABLE_GAMESCOPE_WSI",
    "STEAM_MULTIPLE_XWAYLANDS",
    "STEAM_LAUNCH_WRAPPER_SCOPE",
    "STEAM_USE_MANGOAPP",
    "STEAM_GAMESCOPE_HDR_SUPPORTED",
    "STEAM_GAMESCOPE_VRR_SUPPORTED",
    "STEAM_GAMESCOPE_DYNAMIC_FPSLIMITER",
    "STEAM_ENABLE_FAN_CONTROL",
    "STEAM_GAMESCOPE_COLOR_MANAGED",
    "STEAM_DISABLE_MANGOAPP_ATOM_WORKAROUND",
    "GAMESCOPE_DISPLAY_DISABLED",
];

/// gamescope's version string `<version> (<compiler> <version>)` in the binary's text (the
/// binary is never run: an old build could start a session).
pub fn version_from_binary(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    for (i, _) in text.match_indices(" (") {
        let after = &text[i + 2..];
        let compiler_ok = ["gcc ", "clang ", "GCC ", "Clang "]
            .iter()
            .any(|c| after.starts_with(c) && after[c.len()..].starts_with(|ch: char| ch.is_ascii_digit()));
        if !compiler_ok {
            continue;
        }
        let before = &text[..i];
        let start = before
            .rfind(|c: char| c == ' ' || c == '(' || c == ')' || c == '"' || c.is_control() || c == '\u{fffd}')
            .map(|p| p + before[p..].chars().next().map_or(1, char::len_utf8))
            .unwrap_or(0);
        let cand = &before[start..];
        let parts: Vec<&str> = cand.split('.').collect();
        if parts.len() >= 3
            && parts[..3].iter().all(|p| !p.is_empty() && p.bytes().take_while(u8::is_ascii_digit).count() > 0)
            && cand.starts_with(|c: char| c.is_ascii_digit())
        {
            let v: String = cand
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_' || *c == '+')
                .collect();
            return Some(v);
        }
    }
    None
}

pub(crate) fn gamescope(c: &mut Ctx<'_>) {
    let env = c.env;
    let bin = env.p("/usr/bin/gamescope");
    let installed = bin.is_file();
    let pkg = pkgver(c, "gamescope");
    let (version, src) = match &pkg {
        Some(p) => (Some(p.rsplit_once('-').map(|x| x.0).unwrap_or(p).to_owned()), "package"),
        None => match read_bytes(&bin, 256 << 20).and_then(|b| version_from_binary(&b)) {
            Some(v) => (Some(v), "binary-strings"),
            None => (None, "none"),
        },
    };
    let rt = env.runtime_dir.clone().map(|d| env.p(d));
    let file = gamescope_environment_file(env).map(|f| env.p(f));
    let exists = file.as_ref().is_some_and(|f| f.is_file());
    let age = if exists { file.as_ref().and_then(|f| fsx::age_seconds(f)) } else { None };
    let mut keys = serde_json::Map::new();
    let (mut wl, mut x) = (None, None);
    if let Some(t) = file.as_ref().filter(|_| exists).and_then(|f| read_small(f, 262_144)) {
        for l in t.lines() {
            let Some((k, v)) = l.split_once('=') else { continue };
            if GAMESCOPE_ENV_KEYS.contains(&k) {
                let tok = safe_token(v);
                keys.insert(k.to_owned(), tok.clone().map(Value::String).unwrap_or(Value::Null));
                match k {
                    "GAMESCOPE_WAYLAND_DISPLAY" => wl = tok,
                    "DISPLAY" => x = tok,
                    _ => {}
                }
            }
        }
    }
    let wl_live = wl
        .as_deref()
        .filter(|w| w.starts_with("gamescope-"))
        .and_then(|w| rt.as_ref().map(|d| fsx::is_socket(&d.join(w))));
    let x_live = x
        .as_deref()
        .and_then(|d| d.strip_prefix(':'))
        .and_then(|n| n.split('.').next())
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .map(|n| fsx::is_socket(&env.p(format!("/tmp/.X11-unix/X{n}"))));
    let mut lua = serde_json::Map::new();
    for (key, dir) in [
        ("usrShare", env.p("/usr/share/gamescope/scripts")),
        ("etc", env.p("/etc/gamescope/scripts")),
        ("userConfig", env.p(env.config_home().join("gamescope/scripts"))),
    ] {
        let ex = dir.is_dir();
        let mut n = 0;
        if ex {
            for e in fsx::list_dir(&dir) {
                n += 1;
                let p = dir.join(&e);
                if p.is_dir() {
                    n += fsx::list_dir(&p).len();
                }
            }
        }
        lua.insert(key.into(), json!({"exists": ex, "entries": n}));
    }
    let s = &mut c.f.s;
    s.gamescope_version = version.clone();
    s.gamescope_x = x.clone();
    s.gamescope_x_live = x_live;
    s.gamescope_wl = wl.clone();
    s.gamescope_wl_live = wl_live;
    c.f.data.insert(
        "gamescope".into(),
        json!({"installed": installed, "version": version, "versionSource": src, "packageVersion": pkg,
               "environmentFile": {"exists": exists, "ageSeconds": age, "keys": keys, "waylandSocketLive": wl_live, "xSocketLive": x_live},
               "luaScripts": lua}),
    );
}

const SOM: &str = "com.steampowered.SteamOSManager1";
const SOM_PATH: &str = "/com/steampowered/SteamOSManager1";

pub(crate) fn steamos_manager(c: &mut Ctx<'_>) {
    let env = c.env;
    let binary = env.p("/usr/bin/steamos-manager").exists() || env.p("/usr/lib/steamos-manager").exists();
    let pkg = pkgver(c, "steamos-manager");
    let owned = c.bus.name_has_owner(BusKind::Session, SOM);
    let sys_owned = c.bus.name_has_owner(BusKind::System, SOM);
    let word = |o: Option<bool>| match o {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    };
    let mut ifaces = Vec::new();
    let mut short = Vec::new();
    let mut relayed = Vec::new();
    if owned == Some(true) {
        // Introspection reads interface, method and property names, and property values (the
        // same Properties.GetAll a settings page does). Nothing is called or set.
        let xml = c.bus.introspect(BusKind::Session, SOM, SOM_PATH).unwrap_or_default();
        for i in parse_introspection(&xml).into_iter().filter(|i| i.name.starts_with("com.steampowered.")) {
            let values = c.bus.get_all(BusKind::Session, SOM, SOM_PATH, &i.name).unwrap_or_default();
            let props: Vec<Value> = i
                .properties
                .iter()
                .map(|(n, sig, access)| {
                    let v = values.get(n).cloned().unwrap_or_default();
                    let v = if v.chars().count() <= 160 {
                        v
                    } else {
                        format!("(long value, {} characters, not recorded)", v.chars().count())
                    };
                    json!({"name": n, "signature": sig, "value": v, "access": access})
                })
                .collect();
            let s = i.name.strip_prefix("com.steampowered.SteamOSManager1.").unwrap_or(&i.name).to_owned();
            if s == "RemoteInterface1" {
                if let Some(r) = values.get("RemoteInterfaces") {
                    relayed = r.split('"').skip(1).step_by(2).map(str::to_owned).collect();
                }
            }
            short.push(s);
            ifaces.push(json!({"name": i.name, "properties": props, "methods": i.methods}));
        }
    }
    let unit_user = env.p("/usr/lib/systemd/user/steamos-manager.service").is_file();
    let unit_sys = env.p("/usr/lib/systemd/system/steamos-manager.service").is_file();
    let act_user = env.p(format!("/usr/share/dbus-1/services/{SOM}.service")).is_file();
    let act_sys = env.p(format!("/usr/share/dbus-1/system-services/{SOM}.service")).is_file();
    let devices: Vec<String> = fsx::list_dir(&env.p("/usr/share/steamos-manager/devices"))
        .into_iter()
        .filter(|f| f.ends_with(".toml"))
        .collect();
    let platform = env.p("/usr/share/steamos-manager/platform.toml").is_file();
    // SteamOS Manager loads only *.toml files, whose section names are interface names. Decky's
    // OXP3Deck pauses its TDP control when any file there contains "TdpLimit1" (re-plan B10).
    let mut remotes = Vec::new();
    let mut remote_tdp = false;
    for dir in ["/usr/share/steamos-manager/remotes.d", "/etc/steamos-manager/remotes.d"] {
        let d = env.p(dir);
        for f in fsx::list_dir(&d) {
            let p = d.join(&f);
            if !p.is_file() {
                continue;
            }
            let text = read_small(&p, 1_000_000);
            let secs: Vec<String> = text
                .as_deref()
                .map(|t| {
                    t.lines()
                        .filter_map(|l| l.trim().strip_prefix('[').and_then(|x| x.strip_suffix(']')))
                        .filter(|s| s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.'))
                        .take(32)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let tdp = text.as_deref().map(|t| t.contains("TdpLimit1"));
            if tdp == Some(true) {
                remote_tdp = true;
            }
            remotes.push(json!({"file": format!("{dir}/{f}"), "interfaces": secs, "loadedBySteamosManager": f.ends_with(".toml"), "mentionsTdpLimit1": tdp}));
        }
    }
    let s = &mut c.f.s;
    s.som_binary = binary;
    s.som_package = pkg.clone();
    s.som_running = word(owned).into();
    s.som_system = word(sys_owned).into();
    s.tdp_limit1 = short.iter().any(|i| i == "TdpLimit1");
    s.som_remote_tdp = remote_tdp;
    s.som_relayed = relayed.clone();
    s.som_interfaces = short.clone();
    let tool = if c.bus.available(BusKind::Session) { "zbus" } else { "none" };
    c.f.data.insert(
        "steamosManager".into(),
        json!({
            "binary": binary, "packageVersion": pkg, "userUnitFile": unit_user, "systemUnitFile": unit_sys,
            "userUnitActive": unit_active(&c.f.s, "user", "steamos-manager.service"),
            "systemUnitActive": unit_active(&c.f.s, "system", "steamos-manager.service"),
            "sessionBusActivatable": act_user, "systemBusActivatable": act_sys,
            "sessionBusOwned": word(owned), "systemBusOwned": word(sys_owned), "busTool": tool,
            "interfaces": ifaces, "relayedInterfaces": relayed, "deviceProfiles": devices, "platformToml": platform, "remotes": remotes
        }),
    );
}

/// Packages whose versions the report lists.
pub const PACKAGES: &[&str] = &[
    "gamescope",
    "steamos-manager",
    "inputplumber",
    "hhd",
    "powerstation",
    "power-profiles-daemon",
    "tuned-ppd",
    "bubblewrap",
    "steam",
    "steam-jupiter-stable",
    "steam-jupiter",
    "gamescope-session-cachyos",
    "gamescope-session-steam",
    "gamescope-session-plus",
    "jupiter-hw-support",
    "steamos-powerbuttond",
    "cachyos-handheld",
    "flatpak",
    "python",
    "mesa",
];

pub(crate) fn services(c: &mut Ctx<'_>) {
    let env = c.env;
    let mut out = serde_json::Map::new();
    for (sv, key, bus, unit, scope, bin, proc) in [
        (
            "inputplumber",
            "inputplumber",
            Some("org.shadowblip.InputPlumber"),
            "inputplumber.service",
            "system",
            "/usr/bin/inputplumber",
            Some("inputplumber"),
        ),
        ("hhd", "handheldDaemon", None, "hhd.service", "system", "/usr/bin/hhd", Some("hhd")),
        (
            "powerstation",
            "powerstation",
            Some("org.shadowblip.PowerStation"),
            "powerstation.service",
            "system",
            "/usr/bin/powerstation",
            Some("powerstation"),
        ),
        (
            "power-profiles-daemon",
            "powerProfilesDaemon",
            Some("org.freedesktop.UPower.PowerProfiles"),
            "power-profiles-daemon.service",
            "system",
            "/usr/lib/power-profiles-daemon",
            None,
        ),
        ("tuned-ppd", "tunedPpd", None, "tuned-ppd.service", "system", "/usr/bin/tuned-ppd", None),
        (
            "steamos-powerbuttond",
            "steamosPowerbuttond",
            None,
            "steamos-powerbuttond.service",
            "user",
            "/usr/lib/steamos-powerbuttond",
            None,
        ),
    ] {
        let pv = pkgver(c, sv);
        let u = c.f.s.units.get(&format!("{scope}:{unit}")).cloned().unwrap_or_default();
        let nz = |s: String| if s.is_empty() { Value::Null } else { Value::String(s) };
        let mut binary = env.p(bin).exists();
        if sv == "power-profiles-daemon" && env.p("/usr/libexec/power-profiles-daemon").exists() {
            binary = true;
        }
        let mut o = json!({"packageVersion": pv, "binary": binary, "unit": unit, "unitLoad": nz(u.0), "unitActive": nz(u.1.clone()), "unitFileState": nz(u.3)});
        if let Some(b) = bus {
            let mut owned = c.bus.name_has_owner(BusKind::System, b);
            let mut name = b;
            if sv == "power-profiles-daemon"
                && owned != Some(true)
                && c.bus.name_has_owner(BusKind::System, "net.hadess.PowerProfiles") == Some(true)
            {
                owned = Some(true);
                name = "net.hadess.PowerProfiles";
            }
            o["busName"] = json!(name);
            o["busOwned"] = json!(match owned {
                Some(true) => "yes",
                Some(false) => "no",
                None => "unknown",
            });
            if sv == "power-profiles-daemon" {
                c.f.s.ppd_owned = owned;
                let prof = if owned == Some(true) {
                    let path = format!("/{}", name.replace('.', "/"));
                    c.bus
                        .get_all(BusKind::System, name, &path, name)
                        .and_then(|m| m.get("ActiveProfile").map(|v| v.trim_matches('"').to_owned()))
                        .and_then(|v| safe_token(&v))
                } else {
                    None
                };
                o["activeProfile"] = json!(prof);
            }
            if sv == "inputplumber" {
                c.f.s.inputplumber_active = Some(u.1 == "active" || owned == Some(true));
            }
        }
        if let Some(p) = proc {
            o["processes"] = json!(c.procs.n(match p {
                "inputplumber" => "inputplumber",
                "hhd" => "hhd",
                _ => "powerstation",
            }));
        }
        if sv == "hhd" {
            o["instanceUnits"] =
                c.f.data.get("systemd").and_then(|s| s.get("hhdInstances")).cloned().unwrap_or(json!([]));
        }
        out.insert(key.into(), o);
    }
    c.f.data.insert("services".into(), Value::Object(out));
    let mut pk = Vec::new();
    for name in PACKAGES {
        if let Some(v) = pkgver(c, name) {
            c.f.s.packages.insert((*name).to_owned(), v.clone());
            pk.push(json!({"name": name, "packageVersion": v}));
        }
    }
    c.f.data.insert("packages".into(), Value::Array(pk));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_file_is_protos() {
        let runner = std::sync::Arc::new(crate::env::ScriptedRunner::new());
        let mut env = Env::fake("/tmp/fake-root", "/home/deck", "deck", 1000, runner);
        assert_eq!(gamescope_environment_file(&env), Some(PathBuf::from("/run/user/1000/gamescope-environment")));
        let p = bathys_proto::paths::Paths::from_vars(|k| match k {
            "HOME" => Some("/home/deck".into()),
            "XDG_RUNTIME_DIR" => Some("/run/user/1000".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(gamescope_environment_file(&env), Some(p.gamescope_environment_file()));
        env.runtime_dir = None;
        assert_eq!(gamescope_environment_file(&env), None, "never the process's own runtime directory");
    }

    #[test]
    fn gamescope_version_in_binary() {
        assert_eq!(version_from_binary(b"\x7fELF fake 3.16.30.2 (gcc 14.2.1) fake\x00").as_deref(), Some("3.16.30.2"));
        assert_eq!(
            version_from_binary(b"\x7fELF\x00\x01junk gamescope version %s\x003.16.30.2 (gcc 14.2.1)\x00more")
                .as_deref(),
            Some("3.16.30.2")
        );
        assert_eq!(version_from_binary(b"\x7fELF"), None);
        assert_eq!(version_from_binary(b"x 3.17.0-28-gabc (clang 19.1)").as_deref(), Some("3.17.0-28-gabc"));
    }
}
