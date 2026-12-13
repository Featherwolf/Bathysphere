// SPDX-License-Identifier: GPL-2.0-or-later
//! The Steam restart rule (§4).
//!
//! hostd restarts Steam only when (1) the user asked in a host window (`steam.restart`, trusted
//! clients only), (2) Steam's main process has run for at least 90 s, (3)
//! `/tmp/steamos-short-session-tracker` is absent or empty, and (4) no game is running, or the
//! user confirmed a host dialog that names the running game and says it will be closed. It
//! restarts `steam-launcher.service` through the user manager when that unit exists (the same
//! as `systemctl --user restart steam-launcher.service`), and otherwise refuses with `ENOTSUP`
//! and asks the user to switch to Desktop Mode and back. It never creates
//! `~/.config/inhibit-short-session-tracker`, never writes the tracker (it is opened read-only,
//! without following a link, never blocking) and never kills steamwebhelper. A refused restart
//! is `EBUSY` naming the failed condition.

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use rustix::fs::{Mode, OFlags};

use bathys_proto::api::{DialogKind, DialogOpenPush, HOST_PLUGIN_ID, HOST_PLUGIN_NAME};
use bathys_steam::Steam;

use crate::ctx::HostCtx;
use crate::steam::session::{UserSession, STEAM_LAUNCHER_UNIT};
use crate::types::{rpc_err, AppId, ConnId, ErrorCode, PluginId, RpcResult};

/// The unit of `/proc/<pid>/stat` start times: `USER_HZ`, fixed at 100 in the Linux userspace
/// ABI on every architecture Bathysphere ships for.
const USER_HZ: u64 = 100;

/// Seconds since the process `pid` started, from `<proc>/uptime` and `<proc>/<pid>/stat`.
pub fn process_uptime(proc_root: &Path, pid: u32) -> Option<Duration> {
    let up = std::fs::read_to_string(proc_root.join("uptime")).ok()?;
    let up: f64 = up.split_whitespace().next()?.parse().ok()?;
    let stat = std::fs::read_to_string(proc_root.join(pid.to_string()).join("stat")).ok()?;
    let st = bathys_steam::running::parse_stat(&stat)?;
    let started = st.start_time as f64 / USER_HZ as f64;
    (up.is_finite() && up >= started).then(|| Duration::from_secs_f64(up - started))
}

/// The tracker's non-empty lines: `None` when the file is absent, `Some(0)` when it is empty.
/// Opened read-only with `O_NOFOLLOW | O_NONBLOCK`; anything but a regular file counts as one
/// line (fail closed: hostd will not restart over something it cannot read).
pub fn tracker_lines(path: &Path) -> Option<u64> {
    let fd = match rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::NOENT) => return None,
        Err(_) => return Some(1),
    };
    let mut f = std::fs::File::from(fd);
    if !f.metadata().is_ok_and(|m| m.is_file()) {
        return Some(1);
    }
    let mut buf = Vec::new();
    if (&mut f).take(1024 * 1024).read_to_end(&mut buf).is_err() {
        return Some(1);
    }
    Some(String::from_utf8_lossy(&buf).lines().filter(|l| !l.trim().is_empty()).count() as u64)
}

/// What the restart rule looks at.
pub struct RestartInputs<'a> {
    /// The shared context (clients, dialogs).
    pub ctx: &'a HostCtx,
    /// Steam (its process).
    pub steam: &'a Steam,
    /// The user manager.
    pub session: &'a dyn UserSession,
    /// The short-session tracker.
    pub tracker: &'a Path,
    /// §4: 90 s.
    pub min_uptime: Duration,
    /// The running games with their names.
    pub running: Vec<(AppId, String)>,
}

/// Conditions (2) and (3) of the rule and the launcher unit: `Ok` with Steam's main pid when a
/// restart may go ahead now.
async fn check_conditions(i: &RestartInputs<'_>) -> RpcResult<u32> {
    let busy = |m: String| rpc_err(ErrorCode::Ebusy, m);
    let proc_root = i.steam.config().proc_root.clone();
    let steam = i.steam.clone();
    let uptime =
        tokio::task::spawn_blocking(move || steam.proc().steam_pid().map(|pid| (pid, process_uptime(&proc_root, pid))))
            .await
            .map_err(|e| crate::types::internal(e.to_string()))?;
    let pid = match uptime {
        None => return Err(busy("Steam is not running".into())),
        Some((_, None)) => return Err(busy("Steam's running time cannot be read".into())),
        Some((_, Some(u))) if u < i.min_uptime => {
            return Err(busy(format!(
                "Steam started {} s ago; it must run for {} s first",
                u.as_secs(),
                i.min_uptime.as_secs()
            )))
        }
        Some((pid, Some(_))) => pid,
    };
    let tracker = i.tracker.to_owned();
    let lines = tokio::task::spawn_blocking(move || tracker_lines(&tracker))
        .await
        .map_err(|e| crate::types::internal(e.to_string()))?;
    if let Some(n) = lines.filter(|n| *n > 0) {
        return Err(busy(format!(
            "SteamOS's short-session tracker lists {n} short sessions; restarting Steam now could end Game Mode"
        )));
    }
    // Loaded but inactive in Desktop Mode, where Steam runs outside it: restarting it would not restart this Steam.
    let unit = i.session.unit_state(STEAM_LAUNCHER_UNIT).await?;
    if unit.load != "loaded" || unit.active != "active" {
        return Err(rpc_err(
            ErrorCode::Enotsup,
            "Steam does not run in steam-launcher.service here: in Desktop Mode, close Steam and open it again; in \
             Game Mode, switch to Desktop Mode and back",
        ));
    }
    Ok(pid)
}

/// `steam.restart` requested on `conn`. `rescan` reads the running games again after the
/// confirm dialog: the conditions must still hold when Steam is restarted, not only when the
/// user was asked (Steam may have restarted on its own, a short session may have been recorded,
/// or another game may have started while the dialog was open).
pub async fn restart<F, Fut>(i: RestartInputs<'_>, conn: ConnId, rescan: F) -> RpcResult<()>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Vec<(AppId, String)>>,
{
    let busy = |m: String| rpc_err(ErrorCode::Ebusy, m);
    let info =
        i.ctx.clients().info(conn).ok_or_else(|| rpc_err(ErrorCode::Einval, "the requesting connection is gone"))?;
    if !info.is_trusted() {
        return Err(rpc_err(ErrorCode::Eperm, "only a host window (Home, the overlay or the CLI) may restart Steam"));
    }
    let pid = check_conditions(&i).await?;
    if !i.running.is_empty() {
        let names: Vec<&str> =
            i.running.iter().map(|(_, n)| if n.is_empty() { "A game" } else { n.as_str() }).collect();
        let body = if names.len() == 1 {
            format!("{} is running. Restarting Steam closes it; unsaved progress may be lost.", names[0])
        } else {
            format!("{} are running. Restarting Steam closes them; unsaved progress may be lost.", names.join(", "))
        };
        let dialog = DialogOpenPush {
            dialog_id: String::new(),
            // The reserved host id (§3.2): no installed plugin can have it.
            plugin: PluginId::new(HOST_PLUGIN_ID).map_err(|_| crate::types::internal("host dialog id"))?,
            plugin_name: HOST_PLUGIN_NAME.into(),
            kind: DialogKind::Confirm,
            over: None,
            title: "Restart Steam?".into(),
            body: Some(body),
            lines: None,
            ok: Some("Restart Steam".into()),
            cancel: None,
            destructive: Some(true),
            url: None,
            domain: None,
            knob: None,
            confirm: None,
            prompt: None,
        };
        match i.ctx.svc().dialogs.show(conn, dialog).await {
            Ok(Some(true)) => {}
            Ok(_) => return Err(busy("a game is running and closing it was not confirmed".into())),
            Err(e) if e.code == ErrorCode::Ebusy => return Err(busy("another Bathysphere dialog is open".into())),
            Err(_) => {
                return Err(busy(format!("{} is running; confirm the restart in Bathysphere Home", names.join(", "))))
            }
        }
        // The dialog may have been open for minutes: every condition must still hold now.
        if check_conditions(&i).await? != pid {
            return Err(busy("Steam restarted while the dialog was open; ask again".into()));
        }
        let confirmed: Vec<AppId> = i.running.iter().map(|(a, _)| *a).collect();
        let started: Vec<String> = rescan()
            .await
            .into_iter()
            .filter(|(a, _)| !confirmed.contains(a))
            .map(|(_, n)| if n.is_empty() { "A game".to_owned() } else { n })
            .collect();
        if !started.is_empty() {
            return Err(busy(format!("{} started while the dialog was open; ask again", started.join(", "))));
        }
    }
    i.session.restart_unit(STEAM_LAUNCHER_UNIT).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uptime_from_proc() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("uptime"), "1000.50 4000.00\n").unwrap();
        std::fs::create_dir_all(d.path().join("42")).unwrap();
        // starttime (field 22) = 90000 ticks = 900 s after boot.
        std::fs::write(d.path().join("42/stat"), "42 (steam) S 1 42 42 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 90000 0 0\n")
            .unwrap();
        let u = process_uptime(d.path(), 42).unwrap();
        assert_eq!(u.as_secs(), 100);
        assert!(process_uptime(d.path(), 43).is_none());
    }

    #[test]
    fn tracker_rules() {
        let d = tempfile::tempdir().unwrap();
        let t = d.path().join("tracker");
        assert_eq!(tracker_lines(&t), None);
        std::fs::write(&t, "").unwrap();
        assert_eq!(tracker_lines(&t), Some(0));
        std::fs::write(&t, "\n  \n").unwrap();
        assert_eq!(tracker_lines(&t), Some(0));
        std::fs::write(&t, "1700000000\n1700000100\n").unwrap();
        assert_eq!(tracker_lines(&t), Some(2));
        let l = d.path().join("link");
        std::os::unix::fs::symlink(&t, &l).unwrap();
        assert_eq!(tracker_lines(&l), Some(1), "a link is not followed and counts as not empty");
    }
}
