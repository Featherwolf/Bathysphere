// SPDX-License-Identifier: GPL-2.0-or-later
//! Kernel and host probes hostd runs before it chooses an isolation mode (SPEC §5.1).
//!
//! [`probe`] only reads a few files and makes one syscall (cheap enough for every launch). It
//! records `/proc/sys/kernel/unprivileged_userns_clone` (Debian-style kernels; absent elsewhere),
//! `/proc/sys/user/max_user_namespaces`, AppArmor's `apparmor_restrict_unprivileged_userns` (Ubuntu
//! 23.10+, only meaningful while AppArmor is active), whether `/sys/kernel/security/lsm` lists
//! `landlock`, and the Landlock ABI from `landlock_create_ruleset(NULL, 0, VERSION)`.
//! [`check_bwrap`] actually starts a bwrap sandbox, which is the only reliable userns test.

use std::path::{Path, PathBuf};

use crate::launch::Isolation;
use crate::sys;

/// Where the probes read from. Tests point these at fixture files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbePaths {
    /// `/proc/sys/kernel/unprivileged_userns_clone`
    pub userns_clone: PathBuf,
    /// `/proc/sys/user/max_user_namespaces`
    pub max_user_namespaces: PathBuf,
    /// `/proc/sys/kernel/apparmor_restrict_unprivileged_userns`
    pub apparmor_restrict: PathBuf,
    /// `/sys/module/apparmor/parameters/enabled`
    pub apparmor_enabled: PathBuf,
    /// `/sys/kernel/security/lsm`
    pub lsm: PathBuf,
}

impl Default for ProbePaths {
    fn default() -> Self {
        ProbePaths {
            userns_clone: "/proc/sys/kernel/unprivileged_userns_clone".into(),
            max_user_namespaces: "/proc/sys/user/max_user_namespaces".into(),
            apparmor_restrict: "/proc/sys/kernel/apparmor_restrict_unprivileged_userns".into(),
            apparmor_enabled: "/sys/module/apparmor/parameters/enabled".into(),
            lsm: "/sys/kernel/security/lsm".into(),
        }
    }
}

impl ProbePaths {
    /// The same file names under `root` (`root/proc/sys/...`, `root/sys/...`).
    pub fn under(root: &Path) -> Self {
        let d = ProbePaths::default();
        let re = |p: PathBuf| root.join(p.strip_prefix("/").expect("absolute default"));
        ProbePaths {
            userns_clone: re(d.userns_clone),
            max_user_namespaces: re(d.max_user_namespaces),
            apparmor_restrict: re(d.apparmor_restrict),
            apparmor_enabled: re(d.apparmor_enabled),
            lsm: re(d.lsm),
        }
    }
}

/// Probe results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostProbe {
    /// `uname -r`.
    pub kernel_release: String,
    /// `unprivileged_userns_clone` (`None`: the sysctl does not exist, i.e. not restricted this way).
    pub unprivileged_userns_clone: Option<bool>,
    /// `max_user_namespaces` (`Some(0)` disables user namespaces).
    pub max_user_namespaces: Option<u64>,
    /// AppArmor is active.
    pub apparmor_enabled: bool,
    /// `apparmor_restrict_unprivileged_userns` (`None`: absent).
    pub apparmor_restrict_unprivileged_userns: Option<bool>,
    /// Active LSMs in load order (`None`: securityfs not readable).
    pub lsm: Option<Vec<String>>,
    /// Landlock ABI the kernel offers (`None`: not built in or not enabled at boot).
    pub landlock_abi: Option<u32>,
}

fn read_trim(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_owned())
}

fn read_bool(p: &Path) -> Option<bool> {
    match read_trim(p)?.as_str() {
        "0" | "N" | "n" => Some(false),
        "1" | "Y" | "y" => Some(true),
        s => s.parse::<i64>().ok().map(|v| v != 0),
    }
}

/// Probe the running kernel.
pub fn probe() -> HostProbe {
    probe_with(&ProbePaths::default(), sys::landlock_abi())
}

/// Probe with explicit file locations and a given Landlock ABI (for tests).
pub fn probe_with(paths: &ProbePaths, landlock_abi: Option<u32>) -> HostProbe {
    let lsm = read_trim(&paths.lsm)
        .map(|s| s.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect::<Vec<_>>());
    let apparmor_listed = lsm.as_ref().is_some_and(|l| l.iter().any(|m| m == "apparmor"));
    let apparmor_enabled = read_bool(&paths.apparmor_enabled).unwrap_or(false) || apparmor_listed;
    HostProbe {
        kernel_release: sys::kernel_release(),
        unprivileged_userns_clone: read_bool(&paths.userns_clone),
        max_user_namespaces: read_trim(&paths.max_user_namespaces).and_then(|s| s.parse().ok()),
        apparmor_enabled,
        apparmor_restrict_unprivileged_userns: read_bool(&paths.apparmor_restrict),
        lsm,
        landlock_abi,
    }
}

impl HostProbe {
    /// `/sys/kernel/security/lsm` lists `landlock`.
    pub fn landlock_listed(&self) -> bool {
        self.lsm.as_ref().is_some_and(|l| l.iter().any(|m| m == "landlock"))
    }

    /// What the sysctls say about unprivileged user namespaces (bwrap needs them unless it is
    /// setuid). `Err` names the setting that blocks them.
    pub fn userns_allowed(&self) -> Result<(), String> {
        if self.unprivileged_userns_clone == Some(false) {
            return Err("kernel.unprivileged_userns_clone=0".into());
        }
        if self.max_user_namespaces == Some(0) {
            return Err("user.max_user_namespaces=0".into());
        }
        if self.apparmor_enabled && self.apparmor_restrict_unprivileged_userns == Some(true) {
            return Err("kernel.apparmor_restrict_unprivileged_userns=1 (bwrap needs an AppArmor profile)".into());
        }
        Ok(())
    }

    /// The probe summary recorded in [`crate::IsolationReport::reason`].
    pub fn summary(&self) -> String {
        fn b(v: Option<bool>) -> &'static str {
            match v {
                Some(true) => "1",
                Some(false) => "0",
                None => "absent",
            }
        }
        let mut parts = Vec::new();
        let mut userns = format!("userns: unprivileged_userns_clone={}", b(self.unprivileged_userns_clone));
        if let Some(m) = self.max_user_namespaces {
            userns.push_str(&format!(", max_user_namespaces={m}"));
        }
        if self.apparmor_enabled {
            userns.push_str(&format!(
                ", apparmor_restrict_unprivileged_userns={}",
                b(self.apparmor_restrict_unprivileged_userns)
            ));
        } else {
            userns.push_str(", AppArmor inactive");
        }
        parts.push(userns);
        parts.push(match &self.lsm {
            Some(l) => format!(
                "lsm: {} (landlock {})",
                if l.is_empty() { "none".to_owned() } else { l.join(",") },
                if self.landlock_listed() { "listed" } else { "not listed" }
            ),
            None => "lsm: unreadable".to_owned(),
        });
        parts.push(match self.landlock_abi {
            Some(abi) => format!("landlock ABI {abi}"),
            None => "landlock unavailable".to_owned(),
        });
        parts.join("; ")
    }

    /// Choose the isolation mode: Full when `bwrap` works (the result of [`check_bwrap`]), else
    /// NoBwrap when Landlock works, else refuse (fail closed; no setting overrides this, §5.1).
    pub fn choose(&self, bwrap: &Result<(), String>) -> Result<Isolation, String> {
        match bwrap {
            Ok(()) => Ok(Isolation::Full),
            Err(_) if self.landlock_abi.is_some() => Ok(Isolation::NoBwrap),
            Err(why) => Err(format!("no sandbox available: bwrap unusable ({why}) and Landlock unavailable")),
        }
    }
}

/// Find `name` in `PATH` (or the fixed system directories when `PATH` is unset).
pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".into());
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Start a minimal bwrap sandbox with the same namespace flags as a Full launch and run
/// `/app/bathys-sandbox --version` inside it. `Ok` means bwrap and user namespaces work here.
pub fn check_bwrap(bwrap: &Path, exec: &Path) -> Result<(), String> {
    let libs = crate::elf::needed_binds(exec).map_err(|e| format!("{}: {e}", exec.display()))?;
    let mut cmd = std::process::Command::new(bwrap);
    cmd.args(crate::launch::BWRAP_NAMESPACE_ARGS);
    cmd.arg("--ro-bind").arg(exec).arg(crate::launch::APP_EXEC);
    for l in &libs {
        cmd.arg("--ro-bind").arg(l).arg(l);
    }
    cmd.args(["--proc", "/proc", "--dev", "/dev", "--chdir", "/", "--", crate::launch::APP_EXEC, "--version"]);
    cmd.env_clear().stdin(std::process::Stdio::null());
    let out = cmd.output().map_err(|e| format!("cannot run {}: {e}", bwrap.display()))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if out.status.success() && stdout.starts_with("bathys-sandbox ") {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let first = err.lines().next().unwrap_or("").trim();
        Err(format!("bwrap failed ({}): {}", out.status, if first.is_empty() { "no output" } else { first }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(files: &[(&str, &str)]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for (p, c) in files {
            let f = d.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, c).unwrap();
        }
        d
    }

    #[test]
    fn debian_style_kernel_with_userns_disabled() {
        let d = root(&[
            ("proc/sys/kernel/unprivileged_userns_clone", "0\n"),
            ("sys/kernel/security/lsm", "lockdown,capability,landlock,yama,apparmor\n"),
            ("sys/module/apparmor/parameters/enabled", "Y\n"),
        ]);
        let p = probe_with(&ProbePaths::under(d.path()), Some(4));
        assert_eq!(p.unprivileged_userns_clone, Some(false));
        assert!(p.apparmor_enabled);
        assert_eq!(p.apparmor_restrict_unprivileged_userns, None);
        assert!(p.landlock_listed());
        assert_eq!(p.userns_allowed().unwrap_err(), "kernel.unprivileged_userns_clone=0");
        assert_eq!(
            p.summary(),
            "userns: unprivileged_userns_clone=0, apparmor_restrict_unprivileged_userns=absent; \
             lsm: lockdown,capability,landlock,yama,apparmor (landlock listed); landlock ABI 4"
        );
        assert_eq!(p.choose(&Err("x".into())), Ok(Isolation::NoBwrap));
    }

    #[test]
    fn ubuntu_apparmor_restriction() {
        let d = root(&[
            ("proc/sys/kernel/apparmor_restrict_unprivileged_userns", "1\n"),
            ("proc/sys/user/max_user_namespaces", "63000\n"),
            ("sys/kernel/security/lsm", "lockdown,capability,yama,apparmor"),
        ]);
        let p = probe_with(&ProbePaths::under(d.path()), None);
        assert!(p.apparmor_enabled, "apparmor in the lsm list counts as active");
        assert!(!p.landlock_listed());
        assert!(p.userns_allowed().unwrap_err().contains("apparmor_restrict_unprivileged_userns=1"));
        assert!(p.summary().contains("max_user_namespaces=63000"));
        assert!(p.summary().ends_with("landlock unavailable"));
        assert!(p.choose(&Err("denied".into())).unwrap_err().contains("Landlock unavailable"));
        assert_eq!(p.choose(&Ok(())), Ok(Isolation::Full));
    }

    #[test]
    fn apparmor_sysctl_ignored_when_apparmor_inactive() {
        let d = root(&[
            ("proc/sys/kernel/apparmor_restrict_unprivileged_userns", "1"),
            ("sys/kernel/security/lsm", "capability,landlock"),
            ("sys/module/apparmor/parameters/enabled", "N"),
        ]);
        let p = probe_with(&ProbePaths::under(d.path()), Some(7));
        assert!(!p.apparmor_enabled);
        assert_eq!(p.userns_allowed(), Ok(()));
        assert!(p.summary().contains("AppArmor inactive"));
    }

    #[test]
    fn missing_files_are_reported_as_absent() {
        let d = tempfile::tempdir().unwrap();
        let p = probe_with(&ProbePaths::under(d.path()), None);
        assert_eq!(p.lsm, None);
        assert_eq!(p.max_user_namespaces, None);
        assert_eq!(p.userns_allowed(), Ok(()));
        assert_eq!(
            p.summary(),
            "userns: unprivileged_userns_clone=absent, AppArmor inactive; lsm: unreadable; landlock unavailable"
        );
    }

    #[test]
    fn this_kernel() {
        let p = probe();
        assert!(!p.kernel_release.is_empty());
        // The summary always names all four probes.
        let s = p.summary();
        assert!(s.contains("userns:") && s.contains("lsm:") && s.contains("landlock"), "{s}");
    }
}
