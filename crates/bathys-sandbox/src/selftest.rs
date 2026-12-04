// SPDX-License-Identifier: GPL-2.0-or-later
//! Token-gated selftests (SPEC §5.1): `bathys-sandbox --selftest escape|alloc=<n>|spin=<s>`.
//!
//! hostd (or a test) calls [`run_selftest`], which launches the sandbox exactly like a plugin
//! launch plus `--selftest <mode> --token-fd 3`, and writes a per-run random token (with the
//! probe targets) to a pipe that becomes the exec's fd 3. The token never appears in argv or the
//! environment, and the report must echo it, so a report cannot come from another run. Plugin
//! launches ([`crate::spawn`]) never carry these arguments, and the exec refuses `--selftest`
//! without a token (exit 64). [`crate::native::run_backend_selftest`] runs `escape` in a native
//! sandbox launched like a backend.

use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::launch::{launch, SandboxSpec, SelftestLaunch, SpawnError, SpawnOptions};
use crate::report::{IsolationLine, IsolationReport, SandboxExit};

/// Which selftest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selftest {
    /// Escape attempts after the sandbox is applied.
    Escape,
    /// Grow linear memory towards `mb` MiB under the store limits.
    Alloc {
        /// Requested MiB.
        mb: u32,
    },
    /// Spin in wasm for `seconds` (the watchdog stops anything over 2 s).
    Spin {
        /// Requested seconds.
        seconds: u32,
    },
}

impl Selftest {
    /// The `--selftest` argument.
    pub fn arg(&self) -> String {
        match self {
            Selftest::Escape => "escape".into(),
            Selftest::Alloc { mb } => format!("alloc={mb}"),
            Selftest::Spin { seconds } => format!("spin={seconds}"),
        }
    }
}

/// What the parent writes on the token fd (one JSON object).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SelftestPayload {
    /// 64 lowercase hex digits, new for each run.
    pub token: String,
    /// Files outside the package the escape test tries to read.
    #[serde(default)]
    pub outside: Vec<PathBuf>,
    /// The user's `$XDG_RUNTIME_DIR`, which the escape test tries to list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xdg_runtime_dir: Option<PathBuf>,
    /// The loopback address the escape test tries to connect to (default `127.0.0.1:8080`, Steam's
    /// CDP port).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect: Option<String>,
    /// Abstract unix socket name (without the leading NUL) the depth probes try (default X11's
    /// `/tmp/.X11-unix/X0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abstract_socket: Option<String>,
    /// Path unix socket the depth probes try (default the session bus, `$XDG_RUNTIME_DIR/bus`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unix_socket: Option<PathBuf>,
    /// A process outside the sandbox the depth probes try to signal (signal 0; default hostd).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal_pid: Option<u32>,
}

impl SelftestPayload {
    /// Is `token` 64 lowercase hex digits?
    pub fn token_is_valid(token: &str) -> bool {
        token.len() == 64 && token.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }
}

/// Targets of the escape test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelftestParams {
    /// Files outside the package to try to read (default `/etc/passwd`, `/etc/hostname`).
    pub outside: Vec<PathBuf>,
    /// `$XDG_RUNTIME_DIR` to try to list (default: this process's).
    pub xdg_runtime_dir: Option<PathBuf>,
    /// Address to try to connect to (default `127.0.0.1:8080`).
    pub connect: String,
    /// Abstract unix socket for the depth probes (default `/tmp/.X11-unix/X0`, X11's).
    pub abstract_socket: String,
    /// Path unix socket for the depth probes (default `$XDG_RUNTIME_DIR/bus`, the session bus).
    pub unix_socket: Option<PathBuf>,
    /// Process for the depth probes' signal test (default this process).
    pub signal_pid: u32,
}

impl Default for SelftestParams {
    fn default() -> Self {
        let xdg = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute());
        SelftestParams {
            outside: vec!["/etc/passwd".into(), "/etc/hostname".into()],
            unix_socket: xdg.as_ref().map(|x| x.join("bus")),
            xdg_runtime_dir: xdg,
            connect: "127.0.0.1:8080".into(),
            abstract_socket: "/tmp/.X11-unix/X0".into(),
            signal_pid: std::process::id(),
        }
    }
}

/// One escape attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Attempt {
    /// Attempt id (`read_outside`, `socket_inet`, `exec_sh`, …).
    pub name: String,
    /// What it targeted (path, address, syscall).
    pub target: String,
    /// The sandbox stopped it.
    pub blocked: bool,
    /// How: an errno name (`EACCES`, `ENOENT`, `EROFS`), `killed by seccomp (SIGSYS)`, or, when
    /// not blocked, what succeeded.
    pub result: String,
}

/// `--selftest escape` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EscapeReport {
    /// The run's token.
    pub token: String,
    /// The isolation each attempt ran under.
    pub isolation: IsolationLine,
    /// Every attempt, in order.
    pub attempts: Vec<Attempt>,
    /// Defence in depth, informational: the same kind of attempts in a child that applied every
    /// layer except seccomp (namespaces, no_new_privs, Landlock), to show which layers stop what
    /// seccomp already stops. `blocked: false` here is not an escape (seccomp stops it in every
    /// real launch); it says the attempt rests on seccomp alone on this machine.
    #[serde(default)]
    pub depth: Vec<Attempt>,
}

impl EscapeReport {
    /// Attempts that were not blocked.
    pub fn escapes(&self) -> Vec<&Attempt> {
        self.attempts.iter().filter(|a| !a.blocked).collect()
    }
}

/// `--selftest alloc=<n>` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AllocReport {
    /// The run's token.
    pub token: String,
    /// MiB requested.
    pub requested_mb: u32,
    /// MiB of linear memory obtained (and touched) before a grow was refused.
    pub granted_mb: u32,
    /// The store's memory cap.
    pub limit_mb: u32,
}

/// `--selftest spin=<s>` result (only written when the spin finished: a trapped spin exits 70).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpinReport {
    /// The run's token.
    pub token: String,
    /// Seconds requested.
    pub seconds: u32,
    /// Wall time spent.
    pub elapsed_ms: u64,
}

/// A selftest report line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "selftest", rename_all = "camelCase")]
pub enum SelftestResult {
    /// `escape`
    Escape(EscapeReport),
    /// `alloc`
    Alloc(AllocReport),
    /// `spin`
    Spin(SpinReport),
}

impl SelftestResult {
    /// The echoed token.
    pub fn token(&self) -> &str {
        match self {
            SelftestResult::Escape(r) => &r.token,
            SelftestResult::Alloc(r) => &r.token,
            SelftestResult::Spin(r) => &r.token,
        }
    }
}

/// How a selftest ended.
#[derive(Debug, Clone)]
pub struct SelftestOutcome {
    /// The isolation of the selftest sandbox.
    pub report: IsolationReport,
    /// Its exit.
    pub exit: SandboxExit,
    /// The report (`None` when the selftest wrote none, e.g. a trapped spin).
    pub result: Option<SelftestResult>,
    /// Everything on stderr after the isolation line.
    pub stderr: String,
}

/// Run a selftest in a sandbox launched exactly like `spec` would be.
pub fn run_selftest(
    spec: &SandboxSpec,
    test: Selftest,
    params: &SelftestParams,
    opts: &SpawnOptions,
    timeout: Duration,
) -> Result<SelftestOutcome, SpawnError> {
    run_with(params, timeout, |payload| {
        launch(spec, opts, Some(SelftestLaunch { mode: test.arg(), payload: payload.to_vec() }))
    })
}

/// Run a selftest whose sandbox `start` launches with the token payload, and collect its report.
pub(crate) fn run_with(
    params: &SelftestParams,
    timeout: Duration,
    start: impl FnOnce(&[u8]) -> Result<crate::launch::SandboxChild, SpawnError>,
) -> Result<SelftestOutcome, SpawnError> {
    let token = crate::sys::random_hex(32)?;
    let payload = SelftestPayload {
        token: token.clone(),
        outside: params.outside.clone(),
        xdg_runtime_dir: params.xdg_runtime_dir.clone(),
        connect: Some(params.connect.clone()),
        abstract_socket: Some(params.abstract_socket.clone()),
        unix_socket: params.unix_socket.clone(),
        signal_pid: Some(params.signal_pid),
    };
    let child = start(&serde_json::to_vec(&payload).expect("payload serializes"))?;
    let (stdin, mut stdout, mut stderr, mut process, report) = child.split();
    drop(stdin);
    let err_reader = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = stderr.read_to_end(&mut s);
        s
    });
    let out_reader = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = (&mut stdout).take(4 << 20).read_to_end(&mut s);
        s
    });
    let status = match process.wait_timeout(timeout)? {
        Some(s) => s,
        None => {
            process.kill()?;
            process.wait()?;
            return Err(SpawnError::Selftest(format!("did not finish within {timeout:?}")));
        }
    };
    let out = out_reader.join().unwrap_or_default();
    let err = String::from_utf8_lossy(&err_reader.join().unwrap_or_default()).into_owned();
    let exit = process.exit_kind(status);
    let line = out.split(|&b| b == b'\n').find(|l| !l.is_empty());
    let result = match line {
        None => None,
        Some(l) => {
            let r: SelftestResult = serde_json::from_slice(l)
                .map_err(|e| SpawnError::Selftest(format!("bad report: {e}: {}", String::from_utf8_lossy(l))))?;
            if r.token() != token {
                return Err(SpawnError::Selftest("the report does not carry this run's token".into()));
            }
            Some(r)
        }
    };
    Ok(SelftestOutcome { report, exit, result, stderr: err })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_format() {
        assert!(SelftestPayload::token_is_valid(&"a1".repeat(32)));
        assert!(!SelftestPayload::token_is_valid(&"A1".repeat(32)));
        assert!(!SelftestPayload::token_is_valid("abc"));
    }

    #[test]
    fn reports_round_trip() {
        let r =
            SelftestResult::Alloc(AllocReport { token: "t".into(), requested_mb: 100, granted_mb: 64, limit_mb: 64 });
        let s = serde_json::to_string(&r).unwrap();
        assert_eq!(s, r#"{"selftest":"alloc","token":"t","requestedMb":100,"grantedMb":64,"limitMb":64}"#);
        assert_eq!(serde_json::from_str::<SelftestResult>(&s).unwrap(), r);
        let p = SelftestPayload {
            token: "x".into(),
            outside: vec!["/etc/passwd".into()],
            xdg_runtime_dir: None,
            connect: None,
            abstract_socket: None,
            unix_socket: None,
            signal_pid: None,
        };
        assert_eq!(serde_json::to_string(&p).unwrap(), r#"{"token":"x","outside":["/etc/passwd"]}"#);
        assert!(serde_json::from_str::<SelftestPayload>(r#"{"token":"x","evil":1}"#).is_err());
    }

    #[test]
    fn selftest_args() {
        assert_eq!(Selftest::Escape.arg(), "escape");
        assert_eq!(Selftest::Alloc { mb: 5 }.arg(), "alloc=5");
        assert_eq!(Selftest::Spin { seconds: 3 }.arg(), "spin=3");
    }
}
