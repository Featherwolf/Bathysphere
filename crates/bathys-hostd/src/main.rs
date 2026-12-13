// SPDX-License-Identifier: GPL-2.0-or-later
//! `bathys-hostd`: the Bathysphere host daemon (SPEC §4), run by `bathysphere-hostd.service`.
//!
//! ```text
//! bathys-hostd [--safe] [--foreground] [--log-level error|warn|info|debug|trace]
//! ```
//!
//! - `--safe`: start in safe mode (§4); it stays on until a trusted client clears it.
//! - `--foreground`: log to stderr (the journal under systemd) instead of
//!   `state/logs/hostd.log` (≤ 1 MiB, one rotation).
//! - `--log-level`: default `info`. Broker calls are logged only at `debug`, as
//!   `{method, plugin, duration, code}` (§4).
//!
//! Signals: SIGTERM and SIGINT shut down cleanly (sandboxes stopped, leases released, a clean
//! exit recorded in `runs.json`). When `NOTIFY_SOCKET` is set, `READY=1` is sent once the unix
//! socket listens and `STOPPING=1` when shutdown starts. A restart request (`safemode.set`)
//! re-executes the binary after a clean shutdown, with no `STOPPING=1` and `NOTIFY_SOCKET` handed
//! on (the unit's process never stops). Exit codes: 0 clean, 1 start failure or fatal
//! error, 2 usage.

use std::process::ExitCode;

use tracing_subscriber::EnvFilter;

use bathys_hostd::util::logfile::RotatingFile;
use bathys_hostd::util::notify::NotifySocket;
use bathys_hostd::{Host, HostConfig, ShutdownReason};

const USAGE: &str = "usage: bathys-hostd [--safe] [--foreground] [--log-level error|warn|info|debug|trace]";

#[derive(Debug, Clone, PartialEq, Eq)]
struct Args {
    safe: bool,
    foreground: bool,
    level: String,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut a = Args { safe: false, foreground: false, level: "info".into() };
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--safe" => a.safe = true,
            "--foreground" => a.foreground = true,
            "--log-level" => a.level = it.next().ok_or("--log-level needs a value")?,
            s if s.starts_with("--log-level=") => a.level = s["--log-level=".len()..].to_owned(),
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    if !["error", "warn", "info", "debug", "trace"].contains(&a.level.as_str()) {
        return Err(format!("unknown log level `{}`", a.level));
    }
    Ok(a)
}

fn init_logging(args: &Args, log_file: &std::path::Path) -> Result<(), String> {
    // Only hostd's own crates log above `warn` at the chosen level; dependencies stay quiet.
    let filter = EnvFilter::new(format!(
        "warn,bathys_hostd={0},bathys_steam={0},bathys_system={0},bathys_sandbox={0}",
        args.level
    ));
    let builder = tracing_subscriber::fmt().with_env_filter(filter).with_target(false);
    if args.foreground {
        // Colour only on a terminal; under systemd stderr is the journal.
        use std::io::IsTerminal;
        let ansi = std::io::stderr().is_terminal();
        builder.with_ansi(ansi).with_writer(std::io::stderr).try_init().map_err(|e| e.to_string())
    } else {
        let f = RotatingFile::open(log_file, bathys_proto::paths::LOG_MAX_BYTES)
            .map_err(|e| format!("{}: {e}", log_file.display()))?;
        builder.with_ansi(false).with_writer(std::sync::Mutex::new(f)).try_init().map_err(|e| e.to_string())
    }
}

fn main() -> ExitCode {
    // Read and drop NOTIFY_SOCKET before any thread exists, so no child inherits it (a restart hands it on).
    let notify_raw = std::env::var("NOTIFY_SOCKET").ok();
    let notify = notify_raw.as_deref().and_then(NotifySocket::parse);
    std::env::remove_var("NOTIFY_SOCKET");

    let raw: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse_args(raw.clone()) {
        Ok(a) => a,
        Err(e) if e.is_empty() => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("bathys-hostd: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let paths = match bathys_proto::paths::Paths::from_env() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("bathys-hostd: {e}");
            return ExitCode::from(1);
        }
    };
    let config = HostConfig::production(paths.clone(), args.safe);
    if config.uid == 0 {
        eprintln!("bathys-hostd: refusing to run as root (uid 0): Bathysphere runs as the logged-in user");
        return ExitCode::from(1);
    }
    if !args.foreground {
        if let Err(e) = bathys_hostd::util::fs::ensure_private_dir(&paths.logs_dir(), config.uid) {
            eprintln!("bathys-hostd: cannot prepare {}: {e}", paths.logs_dir().display());
            return ExitCode::from(1);
        }
    }
    if let Err(e) = init_logging(&args, &paths.hostd_log_file()) {
        eprintln!("bathys-hostd: cannot start logging: {e}");
        return ExitCode::from(1);
    }

    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().thread_name("bathys-hostd").build() {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(error = %e, "cannot start the async runtime");
            return ExitCode::from(1);
        }
    };
    let reason = runtime.block_on(run(config, notify.clone()));
    drop(runtime);

    match reason {
        Ok(ShutdownReason::Restart) => restart(&raw, notify_raw.as_deref()),
        Ok(ShutdownReason::Requested) => ExitCode::SUCCESS,
        Ok(ShutdownReason::Fatal(e)) | Err(e) => {
            tracing::error!(error = %e, "bathys-hostd stopped with an error");
            ExitCode::from(1)
        }
    }
}

async fn run(config: HostConfig, notify: Option<NotifySocket>) -> Result<ShutdownReason, String> {
    let handle = Host::start(config).await.map_err(|e| e.to_string())?;
    tracing::info!(
        version = handle.ctx().host_version(),
        safe_mode = handle.ctx().safe_mode().on(),
        "bathys-hostd running"
    );
    if let Some(n) = &notify {
        if let Err(e) = n.send("READY=1\nSTATUS=listening") {
            tracing::warn!(error = %e, "sd_notify READY failed");
        }
    }
    let ctx = handle.ctx().clone();
    let signals = tokio::spawn(async move {
        use tokio::signal::unix::{signal, SignalKind};
        let (Ok(mut term), Ok(mut int), Ok(mut hup)) =
            (signal(SignalKind::terminate()), signal(SignalKind::interrupt()), signal(SignalKind::hangup()))
        else {
            ctx.request_shutdown(ShutdownReason::Fatal("cannot install signal handlers".into()));
            return;
        };
        loop {
            tokio::select! {
                _ = term.recv() => break,
                _ = int.recv() => break,
                _ = hup.recv() => tracing::info!("SIGHUP ignored"),
            }
        }
        ctx.request_shutdown(ShutdownReason::Requested);
    });
    let reason = handle.wait().await;
    tracing::info!(?reason, "shutting down");
    if let (Some(n), Some(s)) = (&notify, stopping(&reason)) {
        let _ = n.send(s);
    }
    signals.abort();
    Ok(handle.shutdown().await)
}

/// What hostd tells systemd as it shuts down: `STOPPING=1`, but not before a restart in place, which keeps the
/// process (systemd would take the unit as stopping and kill it once `TimeoutStopSec` ran out).
fn stopping(reason: &ShutdownReason) -> Option<&'static str> {
    (!matches!(reason, ShutdownReason::Restart)).then_some("STOPPING=1")
}

/// hostd again in place: the same binary and arguments without `--safe` (safe mode now lives in `state/safe-mode`),
/// with `NOTIFY_SOCKET` so it tells systemd it is ready and later stopping.
fn restart_command(exe: std::path::PathBuf, raw: &[String], notify: Option<&str>) -> std::process::Command {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(raw.iter().filter(|a| a.as_str() != "--safe"));
    if let Some(n) = notify {
        cmd.env("NOTIFY_SOCKET", n);
    }
    cmd
}

/// Re-execute hostd in place ([`restart_command`]). Returns only if `exec` failed.
fn restart(raw: &[String], notify: Option<&str>) -> ExitCode {
    use std::os::unix::process::CommandExt;
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("bathys-hostd: cannot restart: {e}");
            return ExitCode::from(1);
        }
    };
    let err = restart_command(exe, raw, notify).exec();
    eprintln!("bathys-hostd: cannot restart: {err}");
    ExitCode::from(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn args() {
        assert_eq!(parse_args(v(&[])).unwrap(), Args { safe: false, foreground: false, level: "info".into() });
        let a = parse_args(v(&["--safe", "--foreground", "--log-level", "debug"])).unwrap();
        assert!(a.safe && a.foreground && a.level == "debug");
        assert_eq!(parse_args(v(&["--log-level=warn"])).unwrap().level, "warn");
        assert!(parse_args(v(&["--log-level", "loud"])).is_err());
        assert!(parse_args(v(&["--log-level"])).is_err());
        assert!(parse_args(v(&["--bogus"])).is_err());
        assert_eq!(parse_args(v(&["--help"])).unwrap_err(), "");
    }

    /// A safe-mode restart in place under the `Type=notify` unit (§2): no `STOPPING=1`, which would have systemd kill
    /// the restarted hostd once `TimeoutStopSec` ran out (the bug-fix review), and the socket handed on.
    #[test]
    fn a_restart_in_place_is_no_stop_to_systemd() {
        assert_eq!(stopping(&ShutdownReason::Restart), None);
        assert_eq!(stopping(&ShutdownReason::Requested), Some("STOPPING=1"));
        assert_eq!(stopping(&ShutdownReason::Fatal("x".into())), Some("STOPPING=1"));
        let cmd = restart_command("/bin/hostd".into(), &v(&["--safe", "--log-level", "debug"]), Some("/run/notify"));
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["--log-level", "debug"]);
        let env: Vec<_> = cmd.get_envs().collect();
        assert_eq!(env, [(std::ffi::OsStr::new("NOTIFY_SOCKET"), Some(std::ffi::OsStr::new("/run/notify")))]);
        assert_eq!(restart_command("/bin/hostd".into(), &[], None).get_envs().count(), 0);
    }
}
