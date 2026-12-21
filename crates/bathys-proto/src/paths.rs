// SPDX-License-Identifier: MIT
//! Paths and endpoints (§2). Every Bathysphere component resolves files, sockets and directories
//! through [`Paths`], so tests can redirect everything with `BATHYS_HOME=<dir>`.
//!
//! Resolution:
//!
//! | what | normal | with `BATHYS_HOME=<dir>` |
//! |---|---|---|
//! | prefix | `$BATHYS_PREFIX`, else `~/.local/lib/bathysphere` | same (falls back to `<dir>/prefix` without `HOME`) |
//! | runtime module | `$BATHYS_RUNTIME_WASM`, else `$prefix/share/bathysphere/runtime.wasm` | same |
//! | Python interpreter | `$BATHYS_PYTHON`, else `$prefix/share/bathysphere/python/bin/python3.14` | same |
//! | data | `$XDG_DATA_HOME/bathysphere` (default `~/.local/share/bathysphere`) | `<dir>/data` |
//! | state | `$XDG_STATE_HOME/bathysphere` (default `~/.local/state/bathysphere`) | `<dir>/state` |
//! | runtime dir | `$XDG_RUNTIME_DIR/bathysphere` (fallback `/run/user/<uid>/bathysphere`) | `<dir>/run` |
//!
//! XDG variables that are empty or relative are ignored, as the XDG Base Directory spec says.
//! `BATHYS_HOME`, `BATHYS_PREFIX`, `BATHYS_RUNTIME_WASM` and `BATHYS_PYTHON` must be absolute
//! (fail closed).
//! Nothing here touches the file system except the `/run/user/<uid>` fallback lookup.

use std::ffi::OsString;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};

use crate::manifest::PluginId;

/// Test/isolation override: data, state and runtime dirs under this directory.
pub const ENV_HOME: &str = "BATHYS_HOME";
/// Install prefix override.
pub const ENV_PREFIX: &str = "BATHYS_PREFIX";
/// Runtime module override.
pub const ENV_RUNTIME_WASM: &str = "BATHYS_RUNTIME_WASM";
/// Python interpreter override (tests and development, §5.5).
pub const ENV_PYTHON: &str = "BATHYS_PYTHON";
/// The pinned interpreter below the prefix (§2, §5.5).
/// Named `python3.N`: the sandbox finds the stdlib by that name (§5.1).
const PYTHON: &str = "share/bathysphere/python/bin/python3.14";

/// Loopback HTTP + WebSocket port for the web UI and the shim.
pub const TCP_PORT: u16 = 33771;
/// LAN port when remote access is on (§8.5).
pub const REMOTE_PORT: u16 = 33772;
/// `systemd --user` unit of hostd.
pub const SYSTEMD_UNIT: &str = "bathysphere-hostd.service";
/// Mode of `hostd.sock` and `token`.
pub const SECRET_FILE_MODE: u32 = 0o600;
/// Mode of the runtime directory.
pub const RUNTIME_DIR_MODE: u32 = 0o700;
/// Mode of extracted package files (before the version dir is made read-only).
pub const PACKAGE_FILE_MODE: u32 = 0o644;
/// Mode of extracted package directories (before read-only).
pub const PACKAGE_DIR_MODE: u32 = 0o755;
/// Mode of package files after install.
pub const READONLY_FILE_MODE: u32 = 0o444;
/// Mode of package directories after install.
pub const READONLY_DIR_MODE: u32 = 0o555;
/// Token length in bytes (hex-encoded in the token file: 64 characters).
pub const TOKEN_BYTES: usize = 32;

/// `127.0.0.1:33771`.
pub const fn local_addr() -> SocketAddr {
    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, TCP_PORT))
}

/// `0.0.0.0:33772` (only when remote access is on).
pub const fn remote_addr() -> SocketAddr {
    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, REMOTE_PORT))
}

/// A plugin's media cache is at most 100 MiB (§2).
pub const MEDIA_CACHE_MAX_BYTES: u64 = 100 * 1024 * 1024;
/// Each log is at most 1 MiB, with one rotation (§2, §5.2).
pub const LOG_MAX_BYTES: u64 = 1024 * 1024;
/// Names CachyOS's gamescope-session deletes in `$XDG_RUNTIME_DIR` (§2 reserved names).
pub const RESERVED_RUNTIME_PREFIXES: [&str; 2] = ["gamescope.", "gamescope-"];
/// The only keys hostd takes from `%t/gamescope-environment` (§2).
pub const GAMESCOPE_ENV_KEYS: [&str; 3] = ["DISPLAY", "GAMESCOPE_WAYLAND_DISPLAY", "XAUTHORITY"];

/// Is `name` reserved in `$XDG_RUNTIME_DIR` (never create it)?
pub fn is_reserved_runtime_name(name: &str) -> bool {
    RESERVED_RUNTIME_PREFIXES.iter().any(|p| name.starts_with(p))
}

/// Parse `%t/gamescope-environment` as data (no shell): `KEY=VALUE` lines, keeping only
/// [`GAMESCOPE_ENV_KEYS`]. Lines without `=`, comments and other keys are ignored; a value is taken
/// as written (no quotes or escapes are interpreted) and dropped if it has a control character.
pub fn parse_gamescope_environment(text: &str) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let Some(key) = GAMESCOPE_ENV_KEYS.iter().copied().find(|g| *g == k.trim()) else { continue };
        if v.chars().any(char::is_control) {
            continue;
        }
        out.retain(|(e, _)| *e != key);
        out.push((key, v.to_owned()));
    }
    out
}

/// Why paths could not be resolved.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathsError {
    /// A Bathysphere override variable holds a relative path.
    #[error("{var} must be an absolute path (got `{value}`)")]
    NotAbsolute {
        /// Variable.
        var: &'static str,
        /// Its value.
        value: String,
    },
    /// Neither `HOME` nor `BATHYS_HOME` (or the needed overrides) is set.
    #[error("HOME is not set (set HOME or BATHYS_HOME)")]
    NoHome,
    /// `XDG_RUNTIME_DIR` is unset and `/run/user/<uid>` does not exist.
    #[error("XDG_RUNTIME_DIR is not set and /run/user/<uid> does not exist")]
    NoRuntimeDir,
}

/// All resolved locations (§2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// Install prefix (`bin/`, `share/`).
    pub prefix: PathBuf,
    /// The runtime module (`runtime.wasm`).
    pub runtime_wasm: PathBuf,
    /// The Python backends' interpreter (§5.5).
    pub python: PathBuf,
    /// Bathysphere data directory (`…/bathysphere` or `$BATHYS_HOME/data`).
    pub data_dir: PathBuf,
    /// Bathysphere state directory.
    pub state_dir: PathBuf,
    /// Bathysphere runtime directory (socket, token).
    pub runtime_dir: PathBuf,
    /// Bathysphere cache directory (`$XDG_CACHE_HOME/bathysphere` or `$BATHYS_HOME/cache`).
    pub cache_dir: PathBuf,
    /// Doctor reports (`~/bathysphere-reports` or `$BATHYS_HOME/reports`).
    pub reports_dir: PathBuf,
    /// The user's home, if known.
    pub home: Option<PathBuf>,
    /// `BATHYS_HOME` was in effect.
    pub isolated: bool,
}

fn non_empty(v: Option<OsString>) -> Option<OsString> {
    v.filter(|s| !s.is_empty())
}

/// An absolute XDG directory, or `None` when unset, empty or relative (XDG spec: ignore).
fn xdg(get: &impl Fn(&str) -> Option<OsString>, var: &str) -> Option<PathBuf> {
    non_empty(get(var)).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// A Bathysphere override: absolute or an error.
fn override_path(get: &impl Fn(&str) -> Option<OsString>, var: &'static str) -> Result<Option<PathBuf>, PathsError> {
    match non_empty(get(var)) {
        None => Ok(None),
        Some(v) => {
            let p = PathBuf::from(&v);
            if p.is_absolute() {
                Ok(Some(p))
            } else {
                Err(PathsError::NotAbsolute { var, value: v.to_string_lossy().into_owned() })
            }
        }
    }
}

#[cfg(unix)]
fn fallback_runtime_dir() -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    // /proc/self is owned by the process's effective uid.
    let uid = std::fs::metadata("/proc/self").ok()?.uid();
    let dir = PathBuf::from(format!("/run/user/{uid}"));
    dir.is_dir().then_some(dir)
}

#[cfg(not(unix))]
fn fallback_runtime_dir() -> Option<PathBuf> {
    None
}

impl Paths {
    /// Resolve from the process environment.
    pub fn from_env() -> Result<Paths, PathsError> {
        Paths::from_vars(|k| std::env::var_os(k))
    }

    /// Resolve from a variable lookup (for tests and for hostd passing an explicit env).
    pub fn from_vars(get: impl Fn(&str) -> Option<OsString>) -> Result<Paths, PathsError> {
        let home = non_empty(get("HOME")).map(PathBuf::from).filter(|p| p.is_absolute());
        let iso = override_path(&get, ENV_HOME)?;
        let prefix = match (override_path(&get, ENV_PREFIX)?, &home, &iso) {
            (Some(p), _, _) => p,
            (None, Some(h), _) => h.join(".local/lib/bathysphere"),
            (None, None, Some(i)) => i.join("prefix"),
            (None, None, None) => return Err(PathsError::NoHome),
        };
        let runtime_wasm = override_path(&get, ENV_RUNTIME_WASM)?.unwrap_or_else(|| prefix.join("share/bathysphere/runtime.wasm"));
        let python = override_path(&get, ENV_PYTHON)?.unwrap_or_else(|| prefix.join(PYTHON));

        let (data_dir, state_dir, runtime_dir, cache_dir, reports_dir) = match &iso {
            Some(i) => (i.join("data"), i.join("state"), i.join("run"), i.join("cache"), i.join("reports")),
            None => {
                let base = |var: &str, default: &str| -> Result<PathBuf, PathsError> {
                    match (xdg(&get, var), &home) {
                        (Some(p), _) => Ok(p),
                        (None, Some(h)) => Ok(h.join(default)),
                        (None, None) => Err(PathsError::NoHome),
                    }
                };
                let data = base("XDG_DATA_HOME", ".local/share")?.join("bathysphere");
                let state = base("XDG_STATE_HOME", ".local/state")?.join("bathysphere");
                let cache = base("XDG_CACHE_HOME", ".cache")?.join("bathysphere");
                let reports = home.as_ref().ok_or(PathsError::NoHome)?.join("bathysphere-reports");
                let run = xdg(&get, "XDG_RUNTIME_DIR").or_else(fallback_runtime_dir).ok_or(PathsError::NoRuntimeDir)?.join("bathysphere");
                (data, state, run, cache, reports)
            }
        };
        Ok(Paths { prefix, runtime_wasm, python, data_dir, state_dir, runtime_dir, cache_dir, reports_dir, home, isolated: iso.is_some() })
    }

    /// Everything under `root`, as with `BATHYS_HOME=root` and `BATHYS_PREFIX=root/prefix`.
    pub fn under(root: &Path) -> Paths {
        let prefix = root.join("prefix");
        Paths {
            runtime_wasm: prefix.join("share/bathysphere/runtime.wasm"),
            python: prefix.join(PYTHON),
            prefix,
            data_dir: root.join("data"),
            state_dir: root.join("state"),
            runtime_dir: root.join("run"),
            cache_dir: root.join("cache"),
            reports_dir: root.join("reports"),
            home: None,
            isolated: true,
        }
    }

    /// The root helper's socket (§12): `/run/bathysphere-helper.sock`, or `<runtime dir>/helper.sock`
    /// with `BATHYS_HOME`.
    pub fn helper_socket(&self) -> PathBuf {
        if self.isolated {
            self.runtime_dir.join("helper.sock")
        } else {
            PathBuf::from("/run/bathysphere-helper.sock")
        }
    }

    /// `$prefix/bin`.
    pub fn bin_dir(&self) -> PathBuf {
        self.prefix.join("bin")
    }

    /// A binary in `$prefix/bin` (`bathys-sandbox`, `bathys-overlay`, …).
    pub fn bin(&self, name: &str) -> PathBuf {
        self.bin_dir().join(name)
    }

    /// `$prefix/share/bathysphere`.
    pub fn share_dir(&self) -> PathBuf {
        self.prefix.join("share/bathysphere")
    }

    /// `$prefix/share/bathysphere/web/`: web UI assets.
    pub fn web_dir(&self) -> PathBuf {
        self.share_dir().join("web")
    }

    /// `$prefix/share/bathysphere/shim/`.
    pub fn shim_dir(&self) -> PathBuf {
        self.share_dir().join("shim")
    }

    /// `shim/shim.js` (L2).
    pub fn shim_js(&self) -> PathBuf {
        self.shim_dir().join("shim.js")
    }

    /// `shim/shim-l3.js` (L3).
    pub fn shim_l3_js(&self) -> PathBuf {
        self.shim_dir().join("shim-l3.js")
    }

    /// `shim/shim-store.js` (L3, §7.4).
    pub fn shim_store_js(&self) -> PathBuf {
        self.shim_dir().join("shim-store.js")
    }

    /// `$prefix/share/bathysphere/media.wasm`: the media worker (§5.1).
    pub fn media_wasm(&self) -> PathBuf {
        self.share_dir().join("media.wasm")
    }

    /// `$prefix/share/bathysphere/l3/`: shipped L3 anchor packs, one per bundler era (§7.3).
    pub fn l3_packs_dir(&self) -> PathBuf {
        self.share_dir().join("l3")
    }

    /// `$prefix/share/bathysphere/media-groups.json` (§3.2).
    pub fn media_groups_file(&self) -> PathBuf {
        self.share_dir().join("media-groups.json")
    }

    /// Pinned TUF root shipped with hostd: `$prefix/share/bathysphere/root.json`.
    pub fn shipped_tuf_root(&self) -> PathBuf {
        self.share_dir().join("root.json")
    }

    /// `data/plugins/`.
    pub fn plugins_dir(&self) -> PathBuf {
        self.data_dir.join("plugins")
    }

    /// `data/plugins/<id>/`.
    pub fn plugin_dir(&self, id: &PluginId) -> PathBuf {
        self.plugins_dir().join(id.as_str())
    }

    /// `data/plugins/<id>/<version>/`: extracted, read-only package.
    pub fn plugin_version_dir(&self, id: &PluginId, version: &semver::Version) -> PathBuf {
        self.plugin_dir(id).join(version.to_string())
    }

    /// `data/plugins/<id>/current`: symlink to the active version dir.
    pub fn plugin_current_link(&self, id: &PluginId) -> PathBuf {
        self.plugin_dir(id).join("current")
    }

    /// `data/plugin-data/`.
    pub fn plugin_data_root(&self) -> PathBuf {
        self.data_dir.join("plugin-data")
    }

    /// `data/plugin-data/<id>/`.
    pub fn plugin_data_dir(&self, id: &PluginId) -> PathBuf {
        self.plugin_data_root().join(id.as_str())
    }

    /// `data/plugin-data/<id>/storage.json`.
    pub fn plugin_storage_file(&self, id: &PluginId) -> PathBuf {
        self.plugin_data_dir(id).join("storage.json")
    }

    /// `data/plugin-data/<id>/secrets.bin`.
    pub fn plugin_secrets_file(&self, id: &PluginId) -> PathBuf {
        self.plugin_data_dir(id).join("secrets.bin")
    }

    /// `data/plugin-data/<id>/files/`.
    pub fn plugin_files_dir(&self, id: &PluginId) -> PathBuf {
        self.plugin_data_dir(id).join("files")
    }

    /// `data/l3/`: developer L3 packs (only while `developerMode` is on, §7.3).
    pub fn developer_l3_dir(&self) -> PathBuf {
        self.data_dir.join("l3")
    }

    /// `data/l3/<name>.json`. `None` unless `name` is a plain file name segment.
    pub fn developer_l3_pack(&self, name: &str) -> Option<PathBuf> {
        (crate::rules::is_path_segment(name) && !name.starts_with('.') && !name.contains('/'))
            .then(|| self.developer_l3_dir().join(format!("{name}.json")))
    }

    /// `state/hardware.json`: each plugin's hardware rules.
    pub fn hardware_file(&self) -> PathBuf {
        self.state_dir.join("hardware.json")
    }

    /// `state/runs.json`: hostd's crash-loop record (§4 Safe mode).
    pub fn runs_file(&self) -> PathBuf {
        self.state_dir.join("runs.json")
    }

    /// `state/safe-mode`: present while hostd is in safe mode (§4).
    pub fn safe_mode_file(&self) -> PathBuf {
        self.state_dir.join("safe-mode")
    }

    /// `state/remote-cert.pem` (0600, §8.5).
    pub fn remote_cert_file(&self) -> PathBuf {
        self.state_dir.join("remote-cert.pem")
    }

    /// `state/remote-key.pem` (0600, §8.5).
    pub fn remote_key_file(&self) -> PathBuf {
        self.state_dir.join("remote-key.pem")
    }

    /// `state/install-manifest.json`: every path the installer and hostd create (§9.4).
    pub fn install_manifest_file(&self) -> PathBuf {
        self.state_dir.join("install-manifest.json")
    }

    /// `hostd.log` in `state/logs/`.
    pub fn hostd_log_file(&self) -> PathBuf {
        self.logs_dir().join("hostd.log")
    }

    /// `cache/media/<id>/`: the plugin's re-encoded images (≤ 100 MiB, LRU, deleted on uninstall).
    pub fn media_cache_dir(&self, id: &PluginId) -> PathBuf {
        self.cache_dir.join("media").join(id.as_str())
    }

    /// `state/state.json`.
    pub fn state_file(&self) -> PathBuf {
        self.state_dir.join("state.json")
    }

    /// `state/tuf/`: verified TUF metadata cache.
    pub fn tuf_dir(&self) -> PathBuf {
        self.state_dir.join("tuf")
    }

    /// `state/logs/`.
    pub fn logs_dir(&self) -> PathBuf {
        self.state_dir.join("logs")
    }

    /// `state/logs/<id>.log`: one plugin's log.
    pub fn plugin_log_file(&self, id: &PluginId) -> PathBuf {
        self.logs_dir().join(format!("{id}.log"))
    }

    /// `state/secrets.key`: the key file (0600) that encrypts every plugin's `secrets.bin`
    /// (§3.3; the file name is not fixed by §2).
    pub fn secrets_key_file(&self) -> PathBuf {
        self.state_dir.join("secrets.key")
    }

    /// `runtime/hostd.sock` (0600, dir 0700).
    pub fn socket_path(&self) -> PathBuf {
        self.runtime_dir.join("hostd.sock")
    }

    /// `runtime/token` (0600): 32 random bytes hex, new each hostd start.
    pub fn token_path(&self) -> PathBuf {
        self.runtime_dir.join("token")
    }

    /// `$XDG_RUNTIME_DIR/gamescope-environment` (§2, read only): the file SteamOS's
    /// `gamescope-session` writes and session units read (`EnvironmentFile=-%t/gamescope-environment`),
    /// next to the runtime directory. Under `BATHYS_HOME` it is `<BATHYS_HOME>/run/gamescope-environment`,
    /// so tests never read the real session's file.
    pub fn gamescope_environment_file(&self) -> PathBuf {
        if self.isolated {
            return self.runtime_dir.join(GAMESCOPE_ENVIRONMENT_FILE);
        }
        self.runtime_dir
            .parent()
            .map(|p| p.join(GAMESCOPE_ENVIRONMENT_FILE))
            .unwrap_or_else(|| self.runtime_dir.join(GAMESCOPE_ENVIRONMENT_FILE))
    }
}

/// The name of the gamescope session's environment file in `$XDG_RUNTIME_DIR`
/// ([`Paths::gamescope_environment_file`]).
pub const GAMESCOPE_ENVIRONMENT_FILE: &str = "gamescope-environment";

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: HashMap<String, OsString> = pairs.iter().map(|(k, v)| (k.to_string(), OsString::from(v))).collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn defaults_follow_xdg() {
        let p = Paths::from_vars(vars(&[("HOME", "/home/deck"), ("XDG_RUNTIME_DIR", "/run/user/1000")])).unwrap();
        assert_eq!(p.prefix, Path::new("/home/deck/.local/lib/bathysphere"));
        assert_eq!(p.bin("bathys-sandbox"), Path::new("/home/deck/.local/lib/bathysphere/bin/bathys-sandbox"));
        assert_eq!(p.runtime_wasm, Path::new("/home/deck/.local/lib/bathysphere/share/bathysphere/runtime.wasm"));
        assert_eq!(p.web_dir(), Path::new("/home/deck/.local/lib/bathysphere/share/bathysphere/web"));
        assert_eq!(p.shim_js(), Path::new("/home/deck/.local/lib/bathysphere/share/bathysphere/shim/shim.js"));
        assert_eq!(p.shim_l3_js(), Path::new("/home/deck/.local/lib/bathysphere/share/bathysphere/shim/shim-l3.js"));
        assert_eq!(p.data_dir, Path::new("/home/deck/.local/share/bathysphere"));
        assert_eq!(p.state_dir, Path::new("/home/deck/.local/state/bathysphere"));
        assert_eq!(p.state_file(), Path::new("/home/deck/.local/state/bathysphere/state.json"));
        assert_eq!(p.tuf_dir(), Path::new("/home/deck/.local/state/bathysphere/tuf"));
        assert_eq!(p.logs_dir(), Path::new("/home/deck/.local/state/bathysphere/logs"));
        assert_eq!(p.socket_path(), Path::new("/run/user/1000/bathysphere/hostd.sock"));
        assert_eq!(p.token_path(), Path::new("/run/user/1000/bathysphere/token"));
        assert_eq!(p.gamescope_environment_file(), Path::new("/run/user/1000/gamescope-environment"));
        assert!(!p.isolated);

        let id = PluginId::new("io.github.alice.notes").unwrap();
        let v = semver::Version::parse("1.2.0").unwrap();
        assert_eq!(p.plugin_version_dir(&id, &v), Path::new("/home/deck/.local/share/bathysphere/plugins/io.github.alice.notes/1.2.0"));
        assert_eq!(p.plugin_current_link(&id), Path::new("/home/deck/.local/share/bathysphere/plugins/io.github.alice.notes/current"));
        assert_eq!(
            p.plugin_storage_file(&id),
            Path::new("/home/deck/.local/share/bathysphere/plugin-data/io.github.alice.notes/storage.json")
        );
        assert_eq!(
            p.plugin_secrets_file(&id),
            Path::new("/home/deck/.local/share/bathysphere/plugin-data/io.github.alice.notes/secrets.bin")
        );
        assert_eq!(p.plugin_files_dir(&id), Path::new("/home/deck/.local/share/bathysphere/plugin-data/io.github.alice.notes/files"));
    }

    #[test]
    fn xdg_overrides_and_relative_values_ignored() {
        let p = Paths::from_vars(vars(&[
            ("HOME", "/home/deck"),
            ("XDG_DATA_HOME", "/data"),
            ("XDG_STATE_HOME", "relative/state"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
        ]))
        .unwrap();
        assert_eq!(p.data_dir, Path::new("/data/bathysphere"));
        assert_eq!(p.state_dir, Path::new("/home/deck/.local/state/bathysphere"), "relative XDG value ignored");
        let p = Paths::from_vars(vars(&[("HOME", "/h"), ("XDG_DATA_HOME", ""), ("XDG_RUNTIME_DIR", "/r")])).unwrap();
        assert_eq!(p.data_dir, Path::new("/h/.local/share/bathysphere"), "empty XDG value ignored");
    }

    #[test]
    fn prefix_and_runtime_overrides() {
        let p = Paths::from_vars(vars(&[("HOME", "/home/deck"), ("XDG_RUNTIME_DIR", "/r"), ("BATHYS_PREFIX", "/opt/bathys")])).unwrap();
        assert_eq!(p.runtime_wasm, Path::new("/opt/bathys/share/bathysphere/runtime.wasm"));
        assert_eq!(p.bin_dir(), Path::new("/opt/bathys/bin"));
        let p = Paths::from_vars(vars(&[
            ("HOME", "/home/deck"),
            ("XDG_RUNTIME_DIR", "/r"),
            ("BATHYS_PREFIX", "/opt/bathys"),
            ("BATHYS_RUNTIME_WASM", "/build/runtime.wasm"),
        ]))
        .unwrap();
        assert_eq!(p.runtime_wasm, Path::new("/build/runtime.wasm"));
        assert_eq!(p.web_dir(), Path::new("/opt/bathys/share/bathysphere/web"));
    }

    #[test]
    fn python_override() {
        let base = [("HOME", "/home/deck"), ("XDG_RUNTIME_DIR", "/r")];
        let p = Paths::from_vars(vars(&base)).unwrap();
        assert_eq!(p.python, Path::new("/home/deck/.local/lib/bathysphere/share/bathysphere/python/bin/python3.14"));
        assert_eq!(Paths::under(Path::new("/t")).python, Path::new("/t/prefix/share/bathysphere/python/bin/python3.14"));
        let p = Paths::from_vars(vars(&[base[0], base[1], ("BATHYS_PYTHON", "/usr/bin/python3.12")])).unwrap();
        assert_eq!(p.python, Path::new("/usr/bin/python3.12"));
        assert!(matches!(
            Paths::from_vars(vars(&[base[0], base[1], ("BATHYS_PYTHON", "python3")])),
            Err(PathsError::NotAbsolute { var: ENV_PYTHON, .. })
        ));
    }

    #[test]
    fn bathys_home_isolates_data_state_runtime() {
        let p = Paths::from_vars(vars(&[
            ("HOME", "/home/deck"),
            ("BATHYS_HOME", "/tmp/t1"),
            ("XDG_DATA_HOME", "/data"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
        ]))
        .unwrap();
        assert!(p.isolated);
        assert_eq!(p.data_dir, Path::new("/tmp/t1/data"));
        assert_eq!(p.state_dir, Path::new("/tmp/t1/state"));
        assert_eq!(p.runtime_dir, Path::new("/tmp/t1/run"));
        assert_eq!(p.socket_path(), Path::new("/tmp/t1/run/hostd.sock"));
        assert_eq!(p.gamescope_environment_file(), Path::new("/tmp/t1/run/gamescope-environment"), "never the real session's file");
        assert_eq!(p.prefix, Path::new("/home/deck/.local/lib/bathysphere"), "prefix is not redirected");
        // Without HOME everything still resolves under BATHYS_HOME.
        let p = Paths::from_vars(vars(&[("BATHYS_HOME", "/tmp/t2")])).unwrap();
        assert_eq!(p.prefix, Path::new("/tmp/t2/prefix"));
        assert_eq!(p.home, None);
        assert_eq!(Paths::under(Path::new("/tmp/t2")).data_dir, p.data_dir);
    }

    #[test]
    fn fails_closed() {
        assert_eq!(
            Paths::from_vars(vars(&[("HOME", "/h"), ("BATHYS_HOME", "rel")])),
            Err(PathsError::NotAbsolute { var: ENV_HOME, value: "rel".into() })
        );
        assert!(matches!(
            Paths::from_vars(vars(&[("HOME", "/h"), ("XDG_RUNTIME_DIR", "/r"), ("BATHYS_RUNTIME_WASM", "x.wasm")])),
            Err(PathsError::NotAbsolute { var: ENV_RUNTIME_WASM, .. })
        ));
        assert_eq!(Paths::from_vars(vars(&[])), Err(PathsError::NoHome));
    }

    #[test]
    fn endpoints() {
        assert_eq!(local_addr().to_string(), "127.0.0.1:33771");
        assert_eq!(remote_addr().to_string(), "0.0.0.0:33772");
    }

    #[test]
    fn v1_1_locations() {
        let p = Paths::from_vars(vars(&[("HOME", "/home/deck"), ("XDG_RUNTIME_DIR", "/run/user/1000")])).unwrap();
        let share = "/home/deck/.local/lib/bathysphere/share/bathysphere";
        assert_eq!(p.media_wasm(), Path::new(&format!("{share}/media.wasm")));
        assert_eq!(p.media_groups_file(), Path::new(&format!("{share}/media-groups.json")));
        assert_eq!(p.cache_dir, Path::new("/home/deck/.cache/bathysphere"));
        let id: PluginId = "io.github.alice.notes".parse().unwrap();
        assert_eq!(p.media_cache_dir(&id), Path::new("/home/deck/.cache/bathysphere/media/io.github.alice.notes"));
        assert_eq!(p.reports_dir, Path::new("/home/deck/bathysphere-reports"));
        assert_eq!(p.install_manifest_file(), Path::new("/home/deck/.local/state/bathysphere/install-manifest.json"));
        assert_eq!(p.hardware_file(), Path::new("/home/deck/.local/state/bathysphere/hardware.json"));
        assert_eq!(p.runs_file(), Path::new("/home/deck/.local/state/bathysphere/runs.json"));
        assert_eq!(p.safe_mode_file(), Path::new("/home/deck/.local/state/bathysphere/safe-mode"));
        assert_eq!(p.remote_cert_file(), Path::new("/home/deck/.local/state/bathysphere/remote-cert.pem"));
        assert_eq!(p.developer_l3_pack("mine").unwrap(), Path::new("/home/deck/.local/share/bathysphere/l3/mine.json"));
        assert_eq!(p.developer_l3_pack("../x"), None);
        let p = Paths::from_vars(vars(&[("HOME", "/home/deck"), ("XDG_CACHE_HOME", "/c"), ("XDG_RUNTIME_DIR", "/r")])).unwrap();
        assert_eq!(p.cache_dir, Path::new("/c/bathysphere"));
        let t = Paths::from_vars(vars(&[("HOME", "/home/deck"), ("BATHYS_HOME", "/tmp/t")])).unwrap();
        assert_eq!(t.cache_dir, Path::new("/tmp/t/cache"));
        assert_eq!(t.reports_dir, Path::new("/tmp/t/reports"));
        assert_eq!(Paths::under(Path::new("/tmp/t")).reports_dir, t.reports_dir);
        assert!(
            is_reserved_runtime_name("gamescope-0")
                && is_reserved_runtime_name("gamescope.lock")
                && !is_reserved_runtime_name("bathysphere")
        );
        let env = parse_gamescope_environment(
            "DISPLAY=:0\nGAMESCOPE_WAYLAND_DISPLAY=gamescope-0\nLD_PRELOAD=/x.so\n# c\nXAUTHORITY=/run/user/1000/xauth_x\nDISPLAY=:1\n",
        );
        assert_eq!(
            env,
            vec![
                ("GAMESCOPE_WAYLAND_DISPLAY", "gamescope-0".into()),
                ("XAUTHORITY", "/run/user/1000/xauth_x".into()),
                ("DISPLAY", ":1".into())
            ]
        );
    }

    #[test]
    fn spec_table_names() {
        let spec = include_str!("../../../docs/spec/SPEC.md");
        let s2 = &spec[spec.find("## 2. Paths and processes").unwrap()..spec.find("## 3. Plugin package").unwrap()];
        for f in [
            "media.wasm",
            "media-groups.json",
            "root.json",
            "install-manifest.json",
            "hardware.json",
            "runs.json",
            "safe-mode",
            "remote-cert.pem",
            "remote-key.pem",
            "secrets.key",
            "hostd.sock",
            "bathysphere-reports",
            "data/l3/",
            "/media/<id>/",
            "shim.js",
            "shim-l3.js",
            "`steamui-webpack.json` and `steamui-vite.json`",
            "`storage.json`, `secrets.bin`, `files/`",
        ] {
            assert!(s2.contains(f), "{f}");
        }
        for k in GAMESCOPE_ENV_KEYS {
            assert!(s2.contains(&format!("`{k}`")), "{k}");
        }
        assert!(s2.contains("`gamescope.*` or `gamescope-*`") && s2.contains("100 MiB") && s2.contains("1 MiB"));
        assert!(s2.contains(&format!("`127.0.0.1:{TCP_PORT}`")) && s2.contains(&format!("`0.0.0.0:{REMOTE_PORT}`")));
    }
}
