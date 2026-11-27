// SPDX-License-Identifier: GPL-2.0-or-later
//! Finding the gamescope session from a `systemd --user` daemon.
//!
//! gamescope itself exports `GAMESCOPE_WAYLAND_DISPLAY` (always; `main.cpp`) and the X
//! displays (`DISPLAY`, `STEAM_GAME_DISPLAY_<n>`) to the processes **it** starts. A user
//! service such as `bathys-hostd` is not one of them, so there are three sources, tried in
//! this order:
//!
//! 1. **The process environment** (`GAMESCOPE_WAYLAND_DISPLAY`, `DISPLAY`): set when hostd
//!    was started inside the session, or when the unit uses
//!    `EnvironmentFile=-%t/gamescope-environment`.
//! 2. **`$XDG_RUNTIME_DIR/gamescope-environment`**: *not* written by gamescope. SteamOS's
//!    `gamescope-session` script writes it (`env > $XDG_RUNTIME_DIR/gamescope-environment`,
//!    right after gamescope reports its displays over the ready socket), and Valve's own
//!    session units read it (`EnvironmentFile=%t/gamescope-environment`). It is `env`
//!    output: unquoted `KEY=VALUE` lines. Whether Bazzite's/ChimeraOS's
//!    `gamescope-session-plus` writes the same file is **unverified**.
//! 3. **A socket scan**: gamescope names its Wayland socket `gamescope-<n>` in
//!    `$XDG_RUNTIME_DIR` (`wlserver.cpp`: `sprintf(wl_display_name, "gamescope-%d", slot)`).
//!    This finds the Wayland side only; the X display stays unknown.
//!
//! A candidate is accepted only if its Wayland socket exists and is a socket, so a stale
//! environment file left behind by a crashed session is skipped. Detection is cheap and
//! has no side effects; call it again whenever the session may have changed.

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Name of the environment file written by SteamOS's `gamescope-session`.
pub const ENVIRONMENT_FILE: &str = "gamescope-environment";

/// Largest environment file read (an `env` dump is a few KiB; anything bigger is ignored).
pub const ENVIRONMENT_FILE_LIMIT: u64 = 1024 * 1024;

/// Where the session information came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionSource {
    /// This process's environment.
    Environment,
    /// `$XDG_RUNTIME_DIR/gamescope-environment`.
    EnvironmentFile(PathBuf),
    /// Found a `gamescope-<n>` socket in `$XDG_RUNTIME_DIR`.
    SocketScan,
}

/// A detected gamescope session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GamescopeSession {
    /// `GAMESCOPE_WAYLAND_DISPLAY`, e.g. `gamescope-0` (relative to `runtime_dir`) or an absolute path.
    pub wayland_display: String,
    /// The X display Steam runs on (`DISPLAY`, e.g. `:0`), if known.
    pub x_display: Option<String>,
    /// `XDG_RUNTIME_DIR` used to resolve relative socket names.
    pub runtime_dir: Option<PathBuf>,
    /// Where this came from.
    pub source: SessionSource,
}

impl GamescopeSession {
    /// Detect from the real process environment.
    pub fn detect() -> Option<GamescopeSession> {
        let env: HashMap<String, String> = std::env::vars().collect();
        Self::detect_with(&env)
    }

    /// Detect using `env` instead of the process environment (tests; or hostd passing a
    /// snapshot). Only `GAMESCOPE_WAYLAND_DISPLAY`, `DISPLAY` and `XDG_RUNTIME_DIR` are read.
    pub fn detect_with(env: &HashMap<String, String>) -> Option<GamescopeSession> {
        let runtime_dir = env
            .get("XDG_RUNTIME_DIR")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);

        if let Some(wl) = env
            .get("GAMESCOPE_WAYLAND_DISPLAY")
            .filter(|s| !s.is_empty())
        {
            let s = GamescopeSession {
                wayland_display: wl.clone(),
                x_display: env.get("DISPLAY").filter(|s| !s.is_empty()).cloned(),
                runtime_dir: runtime_dir.clone(),
                source: SessionSource::Environment,
            };
            if s.socket_exists() {
                return Some(s);
            }
        }

        let dir = runtime_dir?;
        let file = dir.join(ENVIRONMENT_FILE);
        // Non-blocking, regular files only, bounded: a FIFO or a huge file here must not
        // hang or exhaust hostd.
        if let Ok(text) = crate::fs_util::read_text(&file, ENVIRONMENT_FILE_LIMIT) {
            let vars = parse_env_file(&text);
            if let Some(wl) = vars
                .get("GAMESCOPE_WAYLAND_DISPLAY")
                .filter(|s| !s.is_empty())
            {
                let file_runtime = vars
                    .get("XDG_RUNTIME_DIR")
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from);
                let s = GamescopeSession {
                    wayland_display: wl.clone(),
                    x_display: vars.get("DISPLAY").filter(|s| !s.is_empty()).cloned(),
                    runtime_dir: Some(file_runtime.unwrap_or_else(|| dir.clone())),
                    source: SessionSource::EnvironmentFile(file),
                };
                if s.socket_exists() {
                    return Some(s);
                }
            }
        }

        let name = scan_sockets(&dir)?;
        Some(GamescopeSession {
            wayland_display: name,
            x_display: None,
            runtime_dir: Some(dir),
            source: SessionSource::SocketScan,
        })
    }

    /// Absolute path of the Wayland socket, if it can be resolved.
    pub fn wayland_socket(&self) -> Option<PathBuf> {
        let p = Path::new(&self.wayland_display);
        if p.is_absolute() {
            Some(p.to_path_buf())
        } else {
            self.runtime_dir.as_ref().map(|d| d.join(p))
        }
    }

    fn socket_exists(&self) -> bool {
        self.wayland_socket().is_some_and(|p| is_socket(&p))
    }
}

fn is_socket(p: &Path) -> bool {
    fs::metadata(p).is_ok_and(|m| m.file_type().is_socket())
}

/// Parse `env`-style output: one `KEY=VALUE` per line, no quoting. Lines that are not
/// assignments (e.g. continuation lines of multi-line values) are ignored.
pub fn parse_env_file(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if k.is_empty() || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            continue;
        }
        out.insert(k.to_string(), v.to_string());
    }
    out
}

/// Lowest-numbered `gamescope-<n>` socket in `dir`.
fn scan_sockets(dir: &Path) -> Option<String> {
    let mut found: Vec<(u32, String)> = fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let n: u32 = name.strip_prefix("gamescope-")?.parse().ok()?;
            is_socket(&e.path()).then_some((n, name))
        })
        .collect();
    found.sort();
    found.into_iter().next().map(|(_, n)| n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn env_file_parsing() {
        let vars = parse_env_file("PATH=/usr/bin\nDISPLAY=:0\nGAMESCOPE_WAYLAND_DISPLAY=gamescope-0\nX=a=b\n multi\nbad key=1\n");
        assert_eq!(vars["DISPLAY"], ":0");
        assert_eq!(vars["GAMESCOPE_WAYLAND_DISPLAY"], "gamescope-0");
        assert_eq!(vars["X"], "a=b");
        assert!(!vars.contains_key("bad key"));
    }

    #[test]
    fn detection_order_and_staleness() {
        let dir = tempfile::tempdir().unwrap();
        let rt = dir.path().to_str().unwrap();

        // Nothing at all.
        assert_eq!(
            GamescopeSession::detect_with(&env(&[("XDG_RUNTIME_DIR", rt)])),
            None
        );
        assert_eq!(GamescopeSession::detect_with(&env(&[])), None);

        // A stale environment file (socket missing) is ignored.
        fs::write(
            dir.path().join(ENVIRONMENT_FILE),
            "DISPLAY=:0\nGAMESCOPE_WAYLAND_DISPLAY=gamescope-0\n",
        )
        .unwrap();
        assert_eq!(
            GamescopeSession::detect_with(&env(&[("XDG_RUNTIME_DIR", rt)])),
            None
        );

        // Socket appears: the file wins over the scan and provides DISPLAY.
        let _l0 = UnixListener::bind(dir.path().join("gamescope-0")).unwrap();
        let s = GamescopeSession::detect_with(&env(&[("XDG_RUNTIME_DIR", rt)])).unwrap();
        assert_eq!(s.wayland_display, "gamescope-0");
        assert_eq!(s.x_display.as_deref(), Some(":0"));
        assert_eq!(
            s.source,
            SessionSource::EnvironmentFile(dir.path().join(ENVIRONMENT_FILE))
        );
        assert_eq!(s.wayland_socket(), Some(dir.path().join("gamescope-0")));

        // The process environment wins when its socket exists.
        let _l1 = UnixListener::bind(dir.path().join("gamescope-1")).unwrap();
        let s = GamescopeSession::detect_with(&env(&[
            ("XDG_RUNTIME_DIR", rt),
            ("GAMESCOPE_WAYLAND_DISPLAY", "gamescope-1"),
            ("DISPLAY", ":1"),
        ]))
        .unwrap();
        assert_eq!(
            (s.wayland_display.as_str(), s.x_display.as_deref()),
            ("gamescope-1", Some(":1"))
        );
        assert_eq!(s.source, SessionSource::Environment);

        // An environment file that is a FIFO (or a device, or huge) is skipped without
        // blocking; detection falls through to the socket scan.
        fs::remove_file(dir.path().join(ENVIRONMENT_FILE)).unwrap();
        if std::process::Command::new("mkfifo")
            .arg(dir.path().join(ENVIRONMENT_FILE))
            .status()
            .is_ok_and(|s| s.success())
        {
            let s = GamescopeSession::detect_with(&env(&[("XDG_RUNTIME_DIR", rt)])).unwrap();
            assert_eq!(s.source, SessionSource::SocketScan);
        }
        fs::remove_file(dir.path().join(ENVIRONMENT_FILE)).ok();
        fs::write(
            dir.path().join(ENVIRONMENT_FILE),
            "DISPLAY=:0\nGAMESCOPE_WAYLAND_DISPLAY=gamescope-0\n",
        )
        .unwrap();

        // Without a usable file, the scan picks the lowest socket and knows no X display.
        fs::remove_file(dir.path().join(ENVIRONMENT_FILE)).unwrap();
        fs::write(dir.path().join("gamescope-7"), "not a socket").unwrap();
        let s = GamescopeSession::detect_with(&env(&[
            ("XDG_RUNTIME_DIR", rt),
            ("GAMESCOPE_WAYLAND_DISPLAY", "gamescope-9"),
        ]))
        .unwrap();
        assert_eq!(s.source, SessionSource::SocketScan);
        assert_eq!(s.wayland_display, "gamescope-0");
        assert_eq!(s.x_display, None);
    }

    #[test]
    fn absolute_socket_path() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("gs.sock");
        let _l = UnixListener::bind(&sock).unwrap();
        let s = GamescopeSession::detect_with(&env(&[(
            "GAMESCOPE_WAYLAND_DISPLAY",
            sock.to_str().unwrap(),
        )]))
        .unwrap();
        assert_eq!(s.wayland_socket(), Some(sock));
        assert_eq!(s.runtime_dir, None);
    }
}
