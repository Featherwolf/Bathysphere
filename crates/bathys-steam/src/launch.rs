// SPDX-License-Identifier: GPL-2.0-or-later
//! Starting games through `steam://rungameid/<gameid>` (SPEC §3.3 `steam.apps.launch`, L0).
//!
//! The URL is handed to, in order of preference:
//! 1. `steam <url>` when a `steam` executable is on `PATH` (the running client receives it over
//!    its single-instance pipe; if Steam is not running this starts it);
//! 2. `flatpak run com.valvesoftware.Steam <url>` when only the Flatpak is installed;
//! 3. `xdg-open <url>` (the desktop's `steam://` handler).
//!
//! The game id is the app id for Steam apps and `(appid << 32) | 0x02000000` for non-Steam
//! shortcuts (app ids with the high bit set), see [`crate::shortcuts::shortcut_game_id`].
//! Processes are started detached (own process group, stdio to `/dev/null`) and reaped in the
//! background, through the [`CommandRunner`] trait so tests can record instead of spawning.

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use crate::error::{Error, Result};
use crate::paths::FLATPAK_APP_ID;
use crate::shortcuts::{is_shortcut_appid, shortcut_game_id};

/// Runs external programs. [`SystemRunner`] is the real one, [`RecordingRunner`] a fake.
pub trait CommandRunner: Send + Sync + std::fmt::Debug {
    /// Absolute path of `program` if it can be found on `PATH`.
    fn find_program(&self, program: &str) -> Option<PathBuf>;
    /// Start `program args…` detached; do not wait for it to finish.
    fn spawn_detached(&self, program: &Path, args: &[OsString]) -> std::io::Result<()>;
}

/// Real runner: searches `PATH`, spawns with `std::process::Command`.
#[derive(Debug, Clone, Default)]
pub struct SystemRunner {
    path: Option<OsString>,
}

impl SystemRunner {
    /// Use the process's `PATH`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Search this `PATH` value instead of the environment's.
    pub fn with_path(path: impl Into<OsString>) -> Self {
        Self { path: Some(path.into()) }
    }
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

impl CommandRunner for SystemRunner {
    fn find_program(&self, program: &str) -> Option<PathBuf> {
        if program.contains('/') {
            let p = PathBuf::from(program);
            return is_executable(&p).then_some(p);
        }
        let path = self.path.clone().or_else(|| std::env::var_os("PATH"))?;
        std::env::split_paths(&path).map(|d| d.join(program)).find(|p| is_executable(p))
    }

    fn spawn_detached(&self, program: &Path, args: &[OsString]) -> std::io::Result<()> {
        let mut cmd = Command::new(program);
        cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
        let mut child = cmd.spawn()?;
        // Reap it so it does not linger as a zombie; `steam <url>` exits quickly when Steam runs.
        std::thread::Builder::new()
            .name("bathys-steam-reap".into())
            .spawn(move || {
                let _ = child.wait();
            })
            .map(|_| ())
    }
}

/// One recorded invocation of [`RecordingRunner`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedCommand {
    /// Program path.
    pub program: PathBuf,
    /// Arguments.
    pub args: Vec<OsString>,
}

/// Fake runner: a fixed set of "installed" programs; records spawns instead of running them.
#[derive(Debug, Default)]
pub struct RecordingRunner {
    programs: Vec<(String, PathBuf)>,
    calls: Mutex<Vec<RecordedCommand>>,
    fail: bool,
}

impl RecordingRunner {
    /// A runner where `programs` (name, path) are "on PATH".
    pub fn new(programs: &[(&str, &str)]) -> Self {
        Self {
            programs: programs.iter().map(|(n, p)| ((*n).to_owned(), PathBuf::from(p))).collect(),
            calls: Mutex::new(Vec::new()),
            fail: false,
        }
    }

    /// Make every spawn fail with `NotFound`.
    pub fn failing(mut self) -> Self {
        self.fail = true;
        self
    }

    /// Spawns so far.
    pub fn calls(&self) -> Vec<RecordedCommand> {
        self.calls.lock().expect("poisoned").clone()
    }
}

impl CommandRunner for RecordingRunner {
    fn find_program(&self, program: &str) -> Option<PathBuf> {
        self.programs.iter().find(|(n, _)| n == program).map(|(_, p)| p.clone())
    }

    fn spawn_detached(&self, program: &Path, args: &[OsString]) -> std::io::Result<()> {
        if self.fail {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "spawn disabled"));
        }
        self.calls.lock().expect("poisoned").push(RecordedCommand { program: program.to_owned(), args: args.to_vec() });
        Ok(())
    }
}

/// The `steam://rungameid/` id for an app id.
pub fn game_id_for(appid: u32) -> u64 {
    if is_shortcut_appid(appid) {
        shortcut_game_id(appid)
    } else {
        u64::from(appid)
    }
}

/// `steam://rungameid/<gameid>` for an app id.
pub fn rungameid_url(appid: u32) -> String {
    format!("steam://rungameid/{}", game_id_for(appid))
}

/// What [`Launcher::open_url`] ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchCommand {
    /// Program.
    pub program: PathBuf,
    /// Arguments.
    pub args: Vec<OsString>,
}

/// Hands `steam://` URLs to Steam.
#[derive(Debug, Clone)]
pub struct Launcher {
    runner: Arc<dyn CommandRunner>,
    prefer_flatpak: bool,
}

impl Launcher {
    /// A launcher using `runner`. Set `prefer_flatpak` when the Steam root in use is the Flatpak
    /// one, so the URL goes to that client even if a native `steam` is also on `PATH`.
    pub fn new(runner: Arc<dyn CommandRunner>, prefer_flatpak: bool) -> Self {
        Self { runner, prefer_flatpak }
    }

    fn plan(&self, url: &str) -> Option<LaunchCommand> {
        let flatpak = || {
            self.runner.find_program("flatpak").map(|p| LaunchCommand {
                program: p,
                args: vec!["run".into(), FLATPAK_APP_ID.into(), url.into()],
            })
        };
        let native = || self.runner.find_program("steam").map(|p| LaunchCommand { program: p, args: vec![url.into()] });
        let xdg = || self.runner.find_program("xdg-open").map(|p| LaunchCommand { program: p, args: vec![url.into()] });
        if self.prefer_flatpak {
            flatpak().or_else(native).or_else(xdg)
        } else {
            native().or_else(xdg).or_else(flatpak)
        }
    }

    /// Open any `steam://` URL. `Unsupported` when no launcher exists.
    pub fn open_url(&self, url: &str) -> Result<LaunchCommand> {
        if !url.starts_with("steam://") {
            return Err(Error::InvalidArgument(format!("not a steam:// URL: {url}")));
        }
        let cmd = self
            .plan(url)
            .ok_or_else(|| Error::Unsupported("no `steam`, `flatpak` or `xdg-open` found to open steam:// URLs".into()))?;
        self.runner
            .spawn_detached(&cmd.program, &cmd.args)
            .map_err(|source| Error::Spawn { program: cmd.program.display().to_string(), source })?;
        Ok(cmd)
    }

    /// Start a game (Steam app or non-Steam shortcut) by app id.
    pub fn run_game(&self, appid: u32) -> Result<LaunchCommand> {
        if appid == 0 {
            return Err(Error::InvalidArgument("appid 0".into()));
        }
        self.open_url(&rungameid_url(appid))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(rungameid_url(440), "steam://rungameid/440");
        let sc = 0x8000_0001u32;
        assert_eq!(rungameid_url(sc), format!("steam://rungameid/{}", (u64::from(sc) << 32) | 0x0200_0000));
    }

    #[test]
    fn preference_order() {
        let r = Arc::new(RecordingRunner::new(&[("steam", "/usr/bin/steam"), ("xdg-open", "/usr/bin/xdg-open")]));
        let l = Launcher::new(r.clone(), false);
        let c = l.run_game(440).unwrap();
        assert_eq!(c.program, PathBuf::from("/usr/bin/steam"));
        assert_eq!(c.args, vec![OsString::from("steam://rungameid/440")]);

        let r = Arc::new(RecordingRunner::new(&[("xdg-open", "/usr/bin/xdg-open")]));
        let c = Launcher::new(r.clone(), false).run_game(440).unwrap();
        assert_eq!(c.program, PathBuf::from("/usr/bin/xdg-open"));

        let r = Arc::new(RecordingRunner::new(&[("steam", "/usr/bin/steam"), ("flatpak", "/usr/bin/flatpak")]));
        let c = Launcher::new(r.clone(), true).run_game(440).unwrap();
        assert_eq!(c.program, PathBuf::from("/usr/bin/flatpak"));
        assert_eq!(c.args[1], OsString::from(FLATPAK_APP_ID));

        let r = Arc::new(RecordingRunner::new(&[]));
        assert_eq!(Launcher::new(r, false).run_game(440).unwrap_err().code(), "ENOTSUP");
        let r = Arc::new(RecordingRunner::new(&[("steam", "/usr/bin/steam")]).failing());
        assert!(matches!(Launcher::new(r, false).run_game(440), Err(Error::Spawn { .. })));
    }
}
