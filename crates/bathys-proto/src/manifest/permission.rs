// SPDX-License-Identifier: MIT
//! Permissions v1 (§3.3).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::layers::Layer;

macro_rules! permissions {
    ($( $(#[$doc:meta])* $variant:ident = $name:literal, $layer:ident, $plain:literal; )*) => {
        /// A permission a plugin requests in `manifest.json` `permissions` and the user grants at
        /// install.
        ///
        /// The serialized form is the stable string name from §3.3 (see [`Permission::as_str`]).
        /// Methods that need no permission are listed in [`crate::caps`].
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub enum Permission {
            $( $(#[$doc])* #[serde(rename = $name)] $variant, )*
        }

        impl Permission {
            /// Every permission, in §3.3 table order (v1.1 adds the last twelve).
            pub const ALL: &'static [Permission] = &[$(Permission::$variant),*];

            /// The stable name used in manifests, the API and the catalog.
            pub const fn as_str(self) -> &'static str {
                match self { $(Permission::$variant => $name,)* }
            }

            /// The base layer: the first layer of the permission's §3.3 "Layer" cell. The layers a
            /// plugin declares include the base layer of every permission it requests
            /// ([`crate::manifest::Manifest::declared_layers`]). The host may serve a method from
            /// another layer (`steam.apps.current` from L2 notifications,
            /// `steam.apps.launchOptions.get` from L0); that never changes the declared set.
            pub const fn layer(self) -> Layer {
                match self { $(Permission::$variant => Layer::$layer,)* }
            }

            /// The permission in plain words, as the consent prompt shows it (§4).
            pub const fn description(self) -> &'static str {
                match self { $(Permission::$variant => $plain,)* }
            }
        }
    };
}

permissions! {
    /// `storage`: `storage.get/set/delete/keys` (JSON values, one value ≤ 512 KiB, 1 MiB quota).
    Storage = "storage", L1, "Store its own settings and data";
    /// `secrets`: `secrets.get/set/delete` (encrypted at rest).
    Secrets = "secrets", L1, "Store secrets (encrypted on this device)";
    /// `files.plugin`: `fs.*` under the plugin's own `files/` directory (50 MiB quota).
    FilesPlugin = "files.plugin", L1, "Read and write files in its own folder";
    /// `notifications`: `toasts.show` (rate limited).
    Notifications = "notifications", L1, "Show notifications";
    /// `network`: `net.fetch` to the manifest's `network` hosts and non-group `media` hosts only (§5.4).
    Network = "network", L1, "Connect to the servers it lists";
    /// `steam.apps.read`: `steam.apps.list/library/details/current`.
    SteamAppsRead = "steam.apps.read", L0, "See your Steam library and the running game";
    /// `steam.apps.launch`: `steam.apps.launch` (user-initiated only).
    SteamAppsLaunch = "steam.apps.launch", L0, "Launch games when you press its buttons";
    /// `steam.user.read`: `steam.user.current` (persona name and SteamID64).
    SteamUserRead = "steam.user.read", L0, "See your Steam account name and ID";
    /// `steam.artwork`: `steam.artwork.set/reset`.
    SteamArtwork = "steam.artwork", L0, "Change library artwork";
    /// `system.info`: `system.info`, `system.hardware.get`.
    SystemInfo = "system.info", L0, "Read the device model, OS, battery level and hardware status";
    /// `system.performance`: `system.tdp/gpu/gpu.powerProfile/profile/cpuBoost/cpuGovernor/energy/boost.get/set`,
    /// `system.power.conflicts`.
    SystemPerformance = "system.performance", L0, "Change TDP, GPU clock, CPU boost, governor and the performance profile";
    /// `system.battery`: `system.chargeLimit.get/set`, `system.chargeBehaviour.get/set`.
    SystemBattery = "system.battery", L0, "Change the battery charge limit and charging behaviour";
    /// `display.looks`: `display.look.set/clear` (the plugin's own `looks` only).
    DisplayLooks = "display.looks", L0, "Apply its own display looks (color filters)";
    /// `clipboard.write`: `clipboard.write` (user-initiated only, text ≤ 64 KiB).
    ClipboardWrite = "clipboard.write", L1, "Copy text to the clipboard when you press its buttons";
    /// `steam.shim`: `steam.call` and `steam.store.get` (L2; plugin-callable allowlist only, §7.2).
    SteamShim = "steam.shim", L2, "Use Steam's stable API (needs Steam's debug port)";
    /// `steam.apps.launchOptions`: `steam.apps.launchOptions.get/set` (L2; get falls back to L0).
    SteamAppsLaunchOptions = "steam.apps.launchOptions", L2,
        "Can read the launch options of all your games (they may contain passwords or addresses)";
    /// `steam.gamefiles.read`: `steam.gamefiles.find/stat/read/fileVersion`.
    SteamGamefilesRead = "steam.gamefiles.read", L0, "Read the files of installed games and their Proton prefixes";
    /// `steam.shortcuts.read`: no methods of its own; adds shortcuts to `steam.apps.list` and the
    /// `shortcut` field to `steam.apps.details`.
    SteamShortcutsRead = "steam.shortcuts.read", L0,
        "Can read the program, folder and launch options of all your non-Steam shortcuts";
    /// `fs.home.read`: `fs.home.read/stat` (the manifest's `homeRead` paths only).
    FsHomeRead = "fs.home.read", L0, "Read the files in your home folder it lists";
    /// `session.env.read`: `session.env.read` (the manifest's `envRead` names only).
    SessionEnvRead = "session.env.read", L0, "Read the environment variables it lists";
    /// `systemd.user.read`: `systemd.user.units` (the manifest's `userUnits` only).
    SystemdUserRead = "systemd.user.read", L0, "See the state of the user services it lists";
    /// `system.sensors`: `system.sensors.read`.
    SystemSensors = "system.sensors", L0, "Read temperatures, clocks, fan speed and power draw";
    /// `ui.openUrl`: `ui.openUrl` (host confirm, one call per user action).
    UiOpenUrl = "ui.openUrl", L1, "Offer to open web pages, which you confirm";
    /// `system.power.advanced` (Phase H): `system.epp/cpuLimits/socBalance/gpu.range.get/set`, and
    /// `packageW` in `system.sensors.read`.
    SystemPowerAdvanced = "system.power.advanced", L0, "Change CPU energy preference, CPU limits and SoC power balance";
    /// `system.fan` (Phase H): `system.fan.get/set`.
    SystemFan = "system.fan", L0, "Change the fan mode";
    /// `system.profiles` (Phase H): `system.profiles.get/set/clear`.
    SystemProfiles = "system.profiles", L0,
        "Can change boost, energy mode, CPU limits, SoC balance, GPU range, fan and charging pause automatically when a game starts or stops, the charger is plugged or unplugged, the battery falls below a level, or the device wakes";
    /// `fs.system.read` (Phase H): `fs.system.read/stat` (the manifest's `systemRead` paths only).
    FsSystemRead = "fs.system.read", L0, "Read the system files it lists";
    /// `steam.storage`: `steam.storage.usage/clear` (shader cache and compatibility data; each clear confirmed in a
    /// host dialog).
    SteamStorage = "steam.storage", L0, "Clear Steam's shader cache and game data, which you confirm";
    /// `steam.movies`: `steam.movies.set/reset` (Steam's boot and suspend animations).
    SteamMovies = "steam.movies", L0, "Change Steam's startup and suspend animations";
    /// `system.bluetooth`: `system.bluetooth.get/set/connect` (BlueZ: the paired devices, the adapter's power,
    /// connecting a paired device).
    SystemBluetooth = "system.bluetooth", L0, "Turn Bluetooth on or off and connect your paired devices";
    /// `steam.home`: `steam.home.suggest/clear` (one game of the library first on Steam's home screen, drawn by the
    /// L3 `homeSuggestion` point).
    SteamHome = "steam.home", L3, "Suggest a game on Steam's home screen";
}

impl Permission {
    /// Look a permission up by its stable name. Unknown names return `None` (an error in a
    /// manifest: fail closed).
    pub fn from_name(name: &str) -> Option<Permission> {
        Permission::ALL.iter().copied().find(|p| p.as_str() == name)
    }

    /// Permissions added after v1.0: v1.1's twelve and host API 1.2.0's four (the last rows of §3.3).
    pub fn is_v1_1(self) -> bool {
        Permission::ALL.iter().position(|p| *p == self).is_some_and(|i| i >= 15)
    }
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error for [`Permission::from_str`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown permission `{0}`")]
pub struct UnknownPermission(pub String);

impl FromStr for Permission {
    type Err = UnknownPermission;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Permission::from_name(s).ok_or_else(|| UnknownPermission(s.to_owned()))
    }
}

/// Permissions that are not in v1.1 (§3.3 "Not in v1.1"); a manifest naming one is refused like
/// any unknown name.
pub const NOT_IN_V1_1: &[&str] = &["system.reboot", "steam.apps.compatTool.set", "steam.compattools.read", "system.which"];

#[cfg(test)]
mod tests {
    use super::*;

    fn spec_33() -> String {
        let spec = include_str!("../../../../docs/spec/SPEC.md");
        spec.split("### 3.3 Permissions (v1)").nth(1).and_then(|s| s.split("\n### ").next()).expect("§3.3 present").to_owned()
    }

    #[test]
    fn names_round_trip_through_serde_and_from_name() {
        for &p in Permission::ALL {
            let json = serde_json::to_string(&p).unwrap();
            assert_eq!(json, format!("\"{}\"", p.as_str()));
            let back: Permission = serde_json::from_str(&json).unwrap();
            assert_eq!(back, p);
            assert_eq!(Permission::from_name(p.as_str()), Some(p));
            assert_eq!(p.as_str().parse::<Permission>(), Ok(p));
        }
        assert_eq!(Permission::from_name("tier"), None);
        assert!(serde_json::from_str::<Permission>("\"root\"").is_err());
        for n in NOT_IN_V1_1 {
            assert_eq!(Permission::from_name(n), None, "{n}");
        }
        assert_eq!(Permission::ALL.iter().filter(|p| p.is_v1_1()).count(), 16, "v1.1's twelve and host API 1.2.0's four");
    }

    /// §3.3's table is the source of truth: the permission rows in order, and each row's base
    /// layer is the first layer token of its Layer cell.
    #[test]
    fn matches_spec_table_names_and_base_layers() {
        let mut rows = Vec::new();
        for line in spec_33().lines() {
            let Some(rest) = line.strip_prefix("| `") else { continue };
            let name = rest.split('`').next().unwrap().to_owned();
            let layer_cell = line.split('|').nth(3).unwrap().trim();
            let first = layer_cell.split([' ', '(']).next().unwrap();
            let layer = Layer::from_name(&first.to_ascii_lowercase()).unwrap_or_else(|| panic!("{name}: layer `{layer_cell}`"));
            rows.push((name, layer));
        }
        let ours: Vec<(String, Layer)> = Permission::ALL.iter().map(|p| (p.as_str().to_owned(), p.layer())).collect();
        assert_eq!(rows, ours);
    }

    #[test]
    fn not_in_v1_1_list_matches_spec() {
        let s = spec_33();
        let line = s[s.find("Not in v1.1:").unwrap()..].split("Privileged").next().unwrap().to_owned();
        let names: Vec<&str> = line.split('`').skip(1).step_by(2).collect();
        assert_eq!(names, NOT_IN_V1_1);
    }

    #[test]
    fn plain_words_from_section_4() {
        let spec = include_str!("../../../../docs/spec/SPEC.md");
        for p in [Permission::SteamAppsLaunchOptions, Permission::SteamShortcutsRead, Permission::SystemProfiles] {
            let flat = spec.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(flat.contains(&format!("\"{}\"", p.description())), "{p}");
        }
        assert!(Permission::ALL.iter().all(|p| !p.description().is_empty()));
    }
}
