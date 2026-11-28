// SPDX-License-Identifier: GPL-2.0-or-later
//! `HostConfig`: everything [`crate::Host::start`] needs (architect-owned).
//!
//! The host-wide fields are here; each module owns its own `…Config` type in its `mod.rs`
//! (backends, fakes, tunables) with two constructors: `production(&Paths)` (real devices,
//! used by [`HostConfig::production`]) and `fake(&Paths)` (in-process fakes, used by
//! [`HostConfig::fake`] and the integration harness). A module engineer adds fields to their
//! own config type only; nobody edits another module's config.

use std::path::PathBuf;
use std::sync::Arc;

use bathys_proto::paths::Paths;

use crate::ctx::{Clock, SystemClock};
use crate::{api, broker, hardware, registry, steam, supervisor};

/// Host configuration.
#[derive(Clone)]
pub struct HostConfig {
    /// Resolved paths (§2).
    pub paths: Paths,
    /// `--safe`: start in safe mode (§4).
    pub safe: bool,
    /// hostd's uid. Unix-socket peers must match it (§8.1); directories must be owned by it.
    pub uid: u32,
    /// Allow uid 0. Production refuses root (§1 "No root"); only tests in root containers set
    /// this.
    pub allow_root: bool,
    /// The wall clock (monotonic time is `tokio::time`).
    pub clock: Arc<dyn Clock>,
    /// `%t/gamescope-environment` (§2).
    pub gamescope_env_file: PathBuf,
    /// M1.
    pub supervisor: supervisor::SupervisorConfig,
    /// M2.
    pub broker: broker::BrokerConfig,
    /// M3.
    pub steam: steam::SteamConfig,
    /// M4.
    pub api: api::ApiConfig,
    /// M4.
    pub registry: registry::RegistryConfig,
    /// M5.
    pub hardware: hardware::HardwareConfig,
}

impl std::fmt::Debug for HostConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostConfig")
            .field("paths", &self.paths)
            .field("safe", &self.safe)
            .field("uid", &self.uid)
            .finish_non_exhaustive()
    }
}

/// hostd's real uid.
pub fn current_uid() -> u32 {
    rustix::process::getuid().as_raw()
}

impl HostConfig {
    /// The real device: paths from the environment (`BATHYS_HOME` honoured), real backends.
    pub fn production(paths: Paths, safe: bool) -> HostConfig {
        HostConfig {
            safe,
            uid: current_uid(),
            allow_root: false,
            clock: Arc::new(SystemClock),
            gamescope_env_file: paths.gamescope_environment_file(),
            supervisor: supervisor::SupervisorConfig::production(&paths),
            broker: broker::BrokerConfig::production(&paths),
            steam: steam::SteamConfig::production(&paths),
            api: api::ApiConfig::production(&paths),
            registry: registry::RegistryConfig::production(&paths),
            hardware: hardware::HardwareConfig::production(&paths),
            paths,
        }
    }

    /// Everything in-process and fake, for tests: `paths` should come from
    /// `Paths::under(tempdir)`. Root is allowed (CI containers). The runtime launcher refuses
    /// every launch until a test sets `supervisor.launcher` (the harness offers the native
    /// runtime and the real sandbox).
    pub fn fake(paths: Paths) -> HostConfig {
        HostConfig {
            safe: false,
            uid: current_uid(),
            allow_root: true,
            clock: Arc::new(SystemClock),
            gamescope_env_file: paths.gamescope_environment_file(),
            supervisor: supervisor::SupervisorConfig::fake(&paths),
            broker: broker::BrokerConfig::fake(&paths),
            steam: steam::SteamConfig::fake(&paths),
            api: api::ApiConfig::fake(&paths),
            registry: registry::RegistryConfig::fake(&paths),
            hardware: hardware::HardwareConfig::fake(&paths),
            paths,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::path::Path;

    /// HOSTD-PATHS-GSENV: the gamescope environment file comes from bathys-proto's `Paths`
    /// (`$XDG_RUNTIME_DIR/gamescope-environment`; under `BATHYS_HOME`, its `run/`).
    #[test]
    fn the_gamescope_environment_file_is_the_proto_path() {
        let vars = |k: &str| match k {
            "XDG_RUNTIME_DIR" => Some(OsString::from("/run/user/1000")),
            "HOME" => Some(OsString::from("/home/deck")),
            _ => None,
        };
        let real = Paths::from_vars(vars).unwrap();
        let cfg = HostConfig::production(real.clone(), false);
        assert_eq!(cfg.gamescope_env_file, Path::new("/run/user/1000/gamescope-environment"));
        assert_eq!(cfg.gamescope_env_file, real.gamescope_environment_file());
        let d = tempfile::tempdir().unwrap();
        let isolated = Paths::under(d.path());
        assert_eq!(HostConfig::fake(isolated.clone()).gamescope_env_file, isolated.gamescope_environment_file());
        assert!(HostConfig::fake(isolated.clone()).gamescope_env_file.starts_with(&isolated.runtime_dir));
    }
}
