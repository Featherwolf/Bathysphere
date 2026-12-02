// SPDX-License-Identifier: GPL-2.0-or-later
//! System information for the `system.info` broker method (SPEC §3.3, §5.3).
//!
//! Everything is read from files below an injectable root (`/` in production,
//! a fixture tree in tests):
//!
//! | Field | Source |
//! |---|---|
//! | `vendor`, `product` | `sys/class/dmi/id/sys_vendor`, `.../product_name` (falls back to `board_vendor`/`board_name`) |
//! | `os` | `etc/os-release`, falling back to `usr/lib/os-release` (os-release(5) syntax) |
//! | `kernel` | `proc/sys/kernel/osrelease` |
//! | `battery` | the first `sys/class/power_supply/*` with `type` = `Battery` and `scope` ≠ `Device` |
//! | `battery.ac` | `online` of the `Mains` and `USB*` supplies with `scope` ≠ `Device` ([`ac_online`]) |
//! | `steamos` | `ID=steamos` in os-release |
//!
//! Peripheral batteries (controllers, mice) report `scope=Device` and are skipped,
//! so a Bluetooth pad never shows up as the system battery, and neither does a
//! peripheral's charger count as external power.
//!
//! Distribution notes, from the upstream sources:
//! - SteamOS 3 ships `ID=steamos` (`ID_LIKE=arch`).
//! - Bazzite rewrites os-release in `build_files/image-info.sh` to `ID=bazzite`,
//!   `ID_LIKE="fedora"`, `VARIANT_ID=<image name>` (e.g. `bazzite-deck`); its gaming-mode
//!   images are the `*-deck*` ones. Bazzite is **not** SteamOS (`steamos: false`), but its
//!   deck images ship steamos-manager, so hardware control still works there (see
//!   [`crate::steamos_manager`]).
//! - ChimeraOS uses `ID=chimeraos`.
//!
//! All reads are small sysfs/procfs files; the functions are synchronous. From async
//! code either call them directly (they do not block noticeably) or use
//! [`SysInfo::system_info_async`]. Every file is opened non-blocking, must be a regular
//! file and is read up to 64 KiB, so a FIFO, a device node (`/dev/zero`) or a huge file in
//! the tree can neither hang nor exhaust the caller; such a file counts as unreadable.
//! Bytes that are not UTF-8 are replaced with U+FFFD.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::fs_util::{read_text, SMALL_FILE_LIMIT};

/// The `system.info` result, exactly the SPEC §5.3 shape:
/// `{vendor, product, os:{id, name, version}, kernel, battery:{percent, charging, ac}|null, steamos}`.
///
/// Unreadable string fields are empty strings rather than `null`, because the spec only
/// marks `battery` as nullable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemInfo {
    /// DMI system vendor, e.g. `Valve`, `ASUSTeK COMPUTER INC.`.
    pub vendor: String,
    /// DMI product name, e.g. `Jupiter` (Steam Deck LCD), `Galileo` (OLED), `ROG Ally RC71L_RC71L`.
    pub product: String,
    /// Operating system identity from os-release.
    pub os: OsInfo,
    /// Kernel release (`uname -r`).
    pub kernel: String,
    /// System battery, `null` on devices without one.
    pub battery: Option<BatteryInfo>,
    /// `true` when running on SteamOS (`ID=steamos`).
    pub steamos: bool,
}

/// `os` part of [`SystemInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OsInfo {
    /// os-release `ID`, e.g. `steamos`, `bazzite`.
    pub id: String,
    /// os-release `NAME` (or `PRETTY_NAME`).
    pub name: String,
    /// os-release `VERSION_ID` (falls back to `VERSION`, then `BUILD_ID`).
    pub version: String,
}

/// `battery` part of [`SystemInfo`]; also the payload of the `battery.changed` event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatteryInfo {
    /// Charge in percent, 0..=100.
    pub percent: u8,
    /// `true` only while the battery is actually charging (`status` = `Charging`).
    /// A full battery on AC, or one held at a charge limit (`Not charging`), is `false`.
    pub charging: bool,
    /// External power online (SPEC §5.3 `ac`, by [`ac_online`]). Also `true` for a full
    /// battery on AC, or one held at a charge limit on AC, where `charging` is `false`.
    pub ac: bool,
}

/// Is external power online (SPEC §5.2 `battery.changed.ac` and `power.ac`, §11.8 rules)?
///
/// `adapter_online`: `None` when `power_supply` lists no `Mains` or `USB*` supply (peripherals,
/// `scope` = `Device`, left out), else whether one of them reports `online` = 1.
/// `battery_discharging`: `None` without a system battery, else whether its `status` is
/// `Discharging`. An adapter entry decides; without one, a battery that is not discharging
/// means AC; a device with neither runs on mains.
pub fn ac_online(adapter_online: Option<bool>, battery_discharging: Option<bool>) -> bool {
    match adapter_online {
        Some(online) => online,
        None => battery_discharging != Some(true),
    }
}

/// Which distribution we are on, for health reporting and provider notes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Distro {
    /// Valve's SteamOS. `variant` is os-release `VARIANT_ID` (e.g. `steamdeck`), if any.
    SteamOs {
        /// os-release `VARIANT_ID`.
        variant: Option<String>,
    },
    /// Bazzite. `gaming_image` is true for the `*-deck*` images that boot into a
    /// gamescope session and ship steamos-manager, InputPlumber and PowerStation.
    Bazzite {
        /// os-release `VARIANT_ID` (the image name).
        variant: Option<String>,
        /// The image is one of Bazzite's gaming-mode (`deck`) images.
        gaming_image: bool,
    },
    /// ChimeraOS.
    ChimeraOs,
    /// Anything else; carries the os-release `ID` (empty if unknown).
    Other {
        /// os-release `ID`.
        id: String,
    },
}

/// Parsed os-release(5) file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OsRelease {
    fields: BTreeMap<String, String>,
}

impl OsRelease {
    /// Parse os-release text. Follows os-release(5): `KEY=VALUE` lines, `#` comments,
    /// values optionally in single or double quotes, backslash escapes (`\"`, `\\`,
    /// `\$`, `` \` ``) inside double quotes.
    pub fn parse(text: &str) -> Self {
        let mut fields = BTreeMap::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                continue;
            }
            fields.insert(key.to_string(), unquote(value.trim()));
        }
        OsRelease { fields }
    }

    /// Value of `key`, if present.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.fields.get(key).map(String::as_str)
    }

    /// `ID`, lowercased as the spec requires (empty if missing).
    pub fn id(&self) -> String {
        self.get("ID").unwrap_or("").to_ascii_lowercase()
    }

    fn os_info(&self) -> OsInfo {
        OsInfo {
            id: self.id(),
            name: self
                .get("NAME")
                .or_else(|| self.get("PRETTY_NAME"))
                .unwrap_or("")
                .to_string(),
            version: self
                .get("VERSION_ID")
                .or_else(|| self.get("VERSION"))
                .or_else(|| self.get("BUILD_ID"))
                .unwrap_or("")
                .to_string(),
        }
    }

    /// Classify the distribution.
    pub fn distro(&self) -> Distro {
        let variant = self.get("VARIANT_ID").map(str::to_string);
        match self.id().as_str() {
            "steamos" => Distro::SteamOs { variant },
            "bazzite" => {
                let gaming_image = variant.as_deref().is_some_and(|v| v.contains("deck"));
                Distro::Bazzite {
                    variant,
                    gaming_image,
                }
            }
            "chimeraos" => Distro::ChimeraOs,
            other => Distro::Other {
                id: other.to_string(),
            },
        }
    }
}

fn unquote(value: &str) -> String {
    let bytes = value.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\'' {
        return value[1..value.len() - 1].to_string();
    }
    if bytes.len() >= 2 && bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"' {
        let inner = &value[1..value.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some(n @ ('"' | '\\' | '$' | '`')) => out.push(n),
                    Some(n) => {
                        out.push('\\');
                        out.push(n);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        return out;
    }
    value.to_string()
}

/// Reader for system information below a root directory.
#[derive(Debug, Clone)]
pub struct SysInfo {
    root: PathBuf,
}

impl Default for SysInfo {
    fn default() -> Self {
        SysInfo::new()
    }
}

impl SysInfo {
    /// Read from the real system (`/`).
    pub fn new() -> Self {
        SysInfo {
            root: PathBuf::from("/"),
        }
    }

    /// Read from `root` instead of `/` (tests, fixture trees).
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        SysInfo { root: root.into() }
    }

    /// The root this reader uses.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn read_trimmed(&self, rel: impl AsRef<Path>) -> Option<String> {
        read_trimmed_at(&self.root.join(rel))
    }

    /// The `system.info` result.
    pub fn system_info(&self) -> SystemInfo {
        let os_release = self.os_release();
        let os = os_release.os_info();
        let steamos = matches!(os_release.distro(), Distro::SteamOs { .. });
        let (vendor, product) = self.dmi();
        SystemInfo {
            vendor,
            product,
            os,
            kernel: self.kernel().unwrap_or_default(),
            battery: self.battery(),
            steamos,
        }
    }

    /// [`SysInfo::system_info`] on tokio's blocking pool.
    pub async fn system_info_async(&self) -> Result<SystemInfo> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || this.system_info())
            .await
            .map_err(|e| crate::Error::Io(std::io::Error::other(e)))
    }

    /// os-release from `etc/os-release`, else `usr/lib/os-release`; empty if neither exists.
    pub fn os_release(&self) -> OsRelease {
        for rel in ["etc/os-release", "usr/lib/os-release"] {
            if let Ok(text) = read_text(&self.path(rel), SMALL_FILE_LIMIT) {
                return OsRelease::parse(&text);
            }
        }
        OsRelease::default()
    }

    /// Distribution classification from os-release.
    pub fn distro(&self) -> Distro {
        self.os_release().distro()
    }

    /// `(vendor, product)` from DMI, empty strings when unreadable.
    pub fn dmi(&self) -> (String, String) {
        let base = Path::new("sys/class/dmi/id");
        let vendor = self
            .read_trimmed(base.join("sys_vendor"))
            .or_else(|| self.read_trimmed(base.join("board_vendor")))
            .unwrap_or_default();
        let product = self
            .read_trimmed(base.join("product_name"))
            .or_else(|| self.read_trimmed(base.join("board_name")))
            .unwrap_or_default();
        (vendor, product)
    }

    /// Kernel release from `proc/sys/kernel/osrelease`.
    pub fn kernel(&self) -> Option<String> {
        self.read_trimmed("proc/sys/kernel/osrelease")
    }

    /// The system battery, if any (see the module docs for the selection rule), with `ac` from
    /// the external supplies next to it.
    pub fn battery(&self) -> Option<BatteryInfo> {
        let dir = self.path("sys/class/power_supply");
        // Keep the raw names: a lossy conversion would point at a path that does not exist.
        let mut names: Vec<OsString> = fs::read_dir(&dir)
            .ok()?
            .filter_map(|e| e.ok())
            .map(|e| e.file_name())
            .collect();
        names.sort();
        let mut battery: Option<(u8, bool, bool)> = None;
        let mut adapter_online: Option<bool> = None;
        for name in names {
            let entry = dir.join(name);
            let read = |f: &str| read_trimmed_at(&entry.join(f));
            let Some(kind) = read("type") else { continue };
            if read("scope").is_some_and(|s| s.eq_ignore_ascii_case("device")) {
                continue;
            }
            if kind.eq_ignore_ascii_case("battery") {
                if battery.is_none() {
                    battery = Self::read_battery(&entry);
                }
            } else if kind.eq_ignore_ascii_case("mains")
                || kind.to_ascii_lowercase().starts_with("usb")
            {
                let online = read("online").is_some_and(|o| o == "1");
                adapter_online = Some(adapter_online.unwrap_or(false) || online);
            }
        }
        let (percent, charging, discharging) = battery?;
        Some(BatteryInfo {
            percent,
            charging,
            ac: ac_online(adapter_online, Some(discharging)),
        })
    }

    /// `(percent, charging, discharging)` of a non-peripheral `Battery` entry.
    fn read_battery(dir: &Path) -> Option<(u8, bool, bool)> {
        let read = |f: &str| read_trimmed_at(&dir.join(f));
        if read("present").is_some_and(|p| p == "0") {
            return None;
        }
        let num = |f: &str| read(f).and_then(|v| v.parse::<f64>().ok());
        let percent = match num("capacity") {
            Some(c) => c,
            None => {
                let (now, full) = match (num("energy_now"), num("energy_full")) {
                    (Some(n), Some(f)) => (n, f),
                    _ => (num("charge_now")?, num("charge_full")?),
                };
                if full <= 0.0 {
                    return None;
                }
                now * 100.0 / full
            }
        };
        let percent = percent.round().clamp(0.0, 100.0) as u8;
        let status = read("status").unwrap_or_default();
        Some((
            percent,
            status.eq_ignore_ascii_case("charging"),
            status.eq_ignore_ascii_case("discharging"),
        ))
    }
}

fn read_trimmed_at(path: &Path) -> Option<String> {
    let s = read_text(path, SMALL_FILE_LIMIT).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_release_quoting() {
        let r = OsRelease::parse(
            "# comment\nNAME=\"Steam\\\"OS\\\\\"\nID=SteamOS\nVERSION_ID='3.9.1'\nBAD LINE\n=x\nPRETTY_NAME=\"a $b\"\n",
        );
        assert_eq!(r.get("NAME"), Some("Steam\"OS\\"));
        assert_eq!(r.id(), "steamos");
        assert_eq!(r.get("VERSION_ID"), Some("3.9.1"));
        assert_eq!(r.get("PRETTY_NAME"), Some("a $b"));
        assert_eq!(r.get("BAD LINE"), None);
    }

    #[test]
    fn distro_classification() {
        let bz = OsRelease::parse("ID=bazzite\nVARIANT_ID=bazzite-deck-gnome\n");
        assert_eq!(
            bz.distro(),
            Distro::Bazzite {
                variant: Some("bazzite-deck-gnome".into()),
                gaming_image: true
            }
        );
        let bz = OsRelease::parse("ID=bazzite\nVARIANT_ID=bazzite-gnome\n");
        assert!(matches!(
            bz.distro(),
            Distro::Bazzite {
                gaming_image: false,
                ..
            }
        ));
        assert_eq!(OsRelease::parse("ID=chimeraos").distro(), Distro::ChimeraOs);
        assert_eq!(
            OsRelease::parse("").distro(),
            Distro::Other { id: String::new() }
        );
    }

    #[test]
    fn version_fallbacks() {
        let r = OsRelease::parse("ID=x\nNAME=X\nBUILD_ID=2026\n");
        assert_eq!(r.os_info().version, "2026");
        let r = OsRelease::parse("ID=x\nPRETTY_NAME=Pretty\nVERSION=7 (Seven)\n");
        assert_eq!(
            r.os_info(),
            OsInfo {
                id: "x".into(),
                name: "Pretty".into(),
                version: "7 (Seven)".into()
            }
        );
    }
}
