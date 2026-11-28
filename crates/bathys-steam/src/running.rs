// SPDX-License-Identifier: GPL-2.0-or-later
//! Which game is running, read from `/proc` (with an injectable root for tests).
//!
//! Detection mirrors gamescope (`src/Utils/Process.cpp`, `GetAppIdFromReaper` and
//! `GetAppIdFromCgroup`), plus the environment Steam gives games:
//!
//! 1. **Reaper**: Steam starts every game under `ubuntu12_32/reaper` with the command line
//!    `reaper SteamLaunch AppId=<n> -- <command…>`. A process whose `comm` is `reaper` and whose
//!    arguments before `--` contain `SteamLaunch` followed by `AppId=<n>` (n ≠ 0) is a running
//!    game.
//! 2. **cgroup**: a process in a systemd scope named `app-steam-app<n>-<reaperpid>.scope`.
//! 3. **Environment**: `SteamGameId` (64-bit game id; for shortcuts the app id is the high 32
//!    bits) or `SteamAppId` in `/proc/<pid>/environ` (readable for our own processes only).
//!    Steam's own processes (`steam`, `steamwebhelper`, `reaper`) are skipped.
//!
//! When several games are found, [`ProcScanner::current_game`] picks the most recently started
//! one, preferring the reaper source.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::shortcuts::SHORTCUT_GAMEID_TYPE;

/// How a running game was detected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DetectionSource {
    /// `reaper SteamLaunch AppId=<n>` command line.
    Reaper,
    /// `app-steam-app<n>-<pid>.scope` cgroup.
    Cgroup,
    /// `SteamGameId` / `SteamAppId` environment.
    Environment,
}

/// A running game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningGame {
    /// App id (32-bit; shortcut ids have the high bit set).
    pub appid: u32,
    /// The process that identified it (the reaper, for [`DetectionSource::Reaper`]).
    pub pid: u32,
    /// Start time in clock ticks since boot (field 22 of `/proc/<pid>/stat`).
    pub start_time: u64,
    /// How it was found.
    pub source: DetectionSource,
}

/// Fields of `/proc/<pid>/stat` we use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcStat {
    /// `comm` (inside the parentheses).
    pub comm: String,
    /// Parent pid.
    pub ppid: u32,
    /// Start time in clock ticks since boot.
    pub start_time: u64,
}

/// Parse `/proc/<pid>/stat`. `comm` may contain spaces and parentheses, so the fields after it
/// are found from the *last* `)`.
pub fn parse_stat(s: &str) -> Option<ProcStat> {
    let open = s.find('(')?;
    let close = s.rfind(')')?;
    let comm = s.get(open + 1..close)?.to_owned();
    let rest: Vec<&str> = s.get(close + 1..)?.split_whitespace().collect();
    // rest[0] = state (field 3), rest[1] = ppid (field 4), rest[19] = starttime (field 22).
    Some(ProcStat { comm, ppid: rest.get(1)?.parse().ok()?, start_time: rest.get(19)?.parse().ok()? })
}

/// The app id in a reaper command line (`argv` split on NUL), as gamescope reads it.
pub fn appid_from_reaper_cmdline(argv: &[&str]) -> Option<u32> {
    let mut steam_launch = false;
    let mut found = None;
    for arg in argv.iter().skip(1) {
        if *arg == "--" {
            break;
        }
        if *arg == "SteamLaunch" {
            steam_launch = true;
        } else if let Some(v) = arg.strip_prefix("AppId=") {
            if let Ok(id) = v.parse::<u32>() {
                if id != 0 && steam_launch {
                    found = Some(id);
                }
            }
        }
    }
    found
}

/// The app id in a `/proc/<pid>/cgroup` file (`app-steam-app<n>-<pid>.scope`).
pub fn appid_from_cgroup(contents: &str) -> Option<u32> {
    contents.lines().find_map(|line| {
        let path = line.splitn(3, ':').nth(2)?;
        let scope = path.rsplit('/').next()?;
        let rest = scope.strip_prefix("app-steam-app")?.strip_suffix(".scope")?;
        let (id, pid) = rest.split_once('-')?;
        pid.parse::<i64>().ok()?;
        id.parse::<u32>().ok().filter(|&i| i != 0)
    })
}

/// The app id from a process environment (`KEY=VALUE` entries split on NUL).
pub fn appid_from_environ(env: &[&str]) -> Option<u32> {
    let get = |k: &str| env.iter().find_map(|e| e.strip_prefix(k)?.strip_prefix('='));
    if let Some(gid) = get("SteamGameId").and_then(|v| v.trim().parse::<u64>().ok()) {
        if gid > u64::from(u32::MAX) && gid & 0xFF00_0000 == SHORTCUT_GAMEID_TYPE {
            let id = (gid >> 32) as u32;
            if id != 0 {
                return Some(id);
            }
        } else if let Ok(id) = u32::try_from(gid) {
            if id != 0 {
                return Some(id);
            }
        }
    }
    get("SteamAppId").and_then(|v| v.trim().parse::<u32>().ok()).filter(|&i| i != 0)
}

const STEAM_OWN_PROCESSES: [&str; 4] = ["steam", "steamwebhelper", "reaper", "steam-runtime-l"];

/// Scans a proc filesystem.
#[derive(Debug, Clone)]
pub struct ProcScanner {
    root: PathBuf,
    uid: Option<u32>,
}

impl ProcScanner {
    /// The real `/proc`, limited to processes of the calling user.
    pub fn system() -> Self {
        let uid = std::fs::metadata("/proc/self").ok().map(|m| m.uid());
        Self { root: PathBuf::from("/proc"), uid }
    }

    /// A proc tree at `root` (a fake one in tests); no uid filter.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into(), uid: None }
    }

    /// Only consider processes whose `/proc/<pid>` directory is owned by `uid`.
    pub fn with_uid(mut self, uid: Option<u32>) -> Self {
        self.uid = uid;
        self
    }

    /// The proc root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Pids present (numeric directories), filtered by uid when set.
    pub fn pids(&self) -> Vec<u32> {
        let Ok(rd) = std::fs::read_dir(&self.root) else { return Vec::new() };
        let mut pids: Vec<u32> = rd
            .flatten()
            .filter_map(|e| {
                let pid: u32 = e.file_name().to_str()?.parse().ok()?;
                if let Some(uid) = self.uid {
                    if e.metadata().ok()?.uid() != uid {
                        return None;
                    }
                }
                Some(pid)
            })
            .collect();
        pids.sort_unstable();
        pids
    }

    fn read(&self, pid: u32, file: &str) -> Option<Vec<u8>> {
        std::fs::read(self.root.join(pid.to_string()).join(file)).ok()
    }

    /// Parsed `/proc/<pid>/stat`.
    pub fn stat(&self, pid: u32) -> Option<ProcStat> {
        parse_stat(&String::from_utf8_lossy(&self.read(pid, "stat")?))
    }

    /// `/proc/<pid>/cmdline` split on NUL.
    pub fn cmdline(&self, pid: u32) -> Option<Vec<String>> {
        Some(split_nul(&self.read(pid, "cmdline")?))
    }

    /// `/proc/<pid>/environ` split on NUL (None if unreadable).
    pub fn environ(&self, pid: u32) -> Option<Vec<String>> {
        Some(split_nul(&self.read(pid, "environ")?))
    }

    /// True if a process with this pid exists.
    pub fn alive(&self, pid: u32) -> bool {
        self.root.join(pid.to_string()).is_dir()
    }

    /// Pid of a running Steam client (see [`ProcScanner::is_steam_client`]), if any.
    pub fn steam_pid(&self) -> Option<u32> {
        self.pids().into_iter().find(|&pid| self.is_steam_client(pid))
    }

    /// True if `pid` is a Steam client process: `comm` is `steam`, or `argv[0]` ends in
    /// `ubuntu12_32/steam` / `ubuntu12_64/steam`. Used to check that a pid Steam recorded (in
    /// `registry.vdf`) still belongs to Steam rather than to a process that reused the number.
    pub fn is_steam_client(&self, pid: u32) -> bool {
        self.stat(pid).is_some_and(|s| s.comm == "steam")
            || self
                .cmdline(pid)
                .and_then(|a| a.first().cloned())
                .is_some_and(|a0| a0.ends_with("/ubuntu12_32/steam") || a0.ends_with("/ubuntu12_64/steam"))
    }

    /// True if the Steam client is running.
    pub fn steam_running(&self) -> bool {
        self.steam_pid().is_some()
    }

    /// Every running game found by any method, one entry per (appid, source), newest first.
    pub fn running_games(&self) -> Vec<RunningGame> {
        let mut found: Vec<RunningGame> = Vec::new();
        let mut push = |g: RunningGame| match found.iter_mut().find(|f| f.appid == g.appid && f.source == g.source) {
            Some(f) if f.start_time >= g.start_time => {}
            Some(f) => *f = g,
            None => found.push(g),
        };
        for pid in self.pids() {
            let Some(st) = self.stat(pid) else { continue };
            if st.comm == "reaper" {
                if let Some(argv) = self.cmdline(pid) {
                    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
                    if let Some(appid) = appid_from_reaper_cmdline(&refs) {
                        push(RunningGame { appid, pid, start_time: st.start_time, source: DetectionSource::Reaper });
                    }
                }
                continue;
            }
            if let Some(cg) = self.read(pid, "cgroup") {
                if let Some(appid) = appid_from_cgroup(&String::from_utf8_lossy(&cg)) {
                    push(RunningGame { appid, pid, start_time: st.start_time, source: DetectionSource::Cgroup });
                    continue;
                }
            }
            if STEAM_OWN_PROCESSES.contains(&st.comm.as_str()) {
                continue;
            }
            if let Some(env) = self.environ(pid) {
                let refs: Vec<&str> = env.iter().map(String::as_str).collect();
                if let Some(appid) = appid_from_environ(&refs) {
                    push(RunningGame { appid, pid, start_time: st.start_time, source: DetectionSource::Environment });
                }
            }
        }
        found.sort_by(|a, b| a.source.cmp(&b.source).then(b.start_time.cmp(&a.start_time)));
        found
    }

    /// The game in the foreground: the newest reaper launch, else the newest cgroup scope, else
    /// the newest process with a Steam app id in its environment.
    pub fn current_game(&self) -> Option<RunningGame> {
        self.running_games().into_iter().next()
    }
}

fn split_nul(b: &[u8]) -> Vec<String> {
    b.split(|&c| c == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_with_odd_comm() {
        let s = "1234 (we ird) (x)) S 1 1234 1234 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 1 0 98765 0 0";
        let st = parse_stat(s).unwrap();
        assert_eq!(st.comm, "we ird) (x)");
        assert_eq!(st.ppid, 1);
        assert_eq!(st.start_time, 98765);
    }

    #[test]
    fn reaper_rules() {
        assert_eq!(appid_from_reaper_cmdline(&["reaper", "SteamLaunch", "AppId=620", "--", "x"]), Some(620));
        assert_eq!(appid_from_reaper_cmdline(&["reaper", "AppId=620", "SteamLaunch", "--"]), None);
        assert_eq!(appid_from_reaper_cmdline(&["reaper", "SteamLaunch", "AppId=0", "--"]), None);
        assert_eq!(appid_from_reaper_cmdline(&["reaper", "SteamLaunch", "--", "AppId=7"]), None);
        assert_eq!(
            appid_from_reaper_cmdline(&["reaper", "SteamLaunch", "AppId=3000000000", "--"]),
            Some(3_000_000_000)
        );
    }

    #[test]
    fn cgroup_and_env() {
        assert_eq!(
            appid_from_cgroup(
                "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-steam-app1091500-4242.scope\n"
            ),
            Some(1091500)
        );
        assert_eq!(appid_from_cgroup("0::/user.slice/session-2.scope\n"), None);
        let gid = crate::shortcuts::shortcut_game_id(0x8123_4567).to_string();
        let kv = format!("SteamGameId={gid}");
        assert_eq!(appid_from_environ(&["A=1", &kv]), Some(0x8123_4567));
        assert_eq!(appid_from_environ(&["SteamAppId=440"]), Some(440));
        assert_eq!(appid_from_environ(&["SteamGameId=440", "SteamAppId=0"]), Some(440));
        assert_eq!(appid_from_environ(&["SteamAppId=0"]), None);
    }
}
