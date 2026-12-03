// SPDX-License-Identifier: GPL-2.0-or-later
//! Launching one sandbox (SPEC §5.1): `spawn(&SandboxSpec) -> Result<SandboxChild>`.
//!
//! A launch is `[scope prefix] [bwrap …] bathys-sandbox …`:
//! - the scope prefix (default `systemd-run --user --scope -p MemoryMax=96M -p MemorySwapMax=0
//!   -p CPUQuota=50% --`) comes from a [`ScopeRunner`]; if it is refused the sandbox is started
//!   again without it and the report says `no cgroup limits`;
//! - Full isolation wraps the exec in bwrap with every namespace unshared and only `/app` and
//!   `/plugin` bound (plus the exec's shared libraries if it is not static);
//! - the exec applies no_new_privs, Landlock and seccomp itself and announces the result on its
//!   first stderr line, which `spawn` reads, checks and turns into the [`IsolationReport`].
//!
//! Note for callers: bwrap's `--die-with-parent` and the exec's own `PR_SET_PDEATHSIG` fire when
//! the *thread* that spawned the sandbox exits, so spawn from a long-lived thread.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io;
use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::probe::{self, HostProbe};
use crate::report::{parse_stderr_line, IsolationLine, IsolationReport, SandboxExit, StderrLine};
use crate::sys;

/// The exec inside bwrap.
pub const APP_EXEC: &str = "/app/bathys-sandbox";
/// The module inside bwrap.
pub const APP_WASM: &str = "/app/runtime.wasm";
/// The precompiled module inside bwrap.
pub const APP_CWASM: &str = "/app/runtime.cwasm";
/// The plugin package inside bwrap (and the WASI preopen name in every mode).
pub const PLUGIN_MOUNT: &str = "/plugin";
/// The fd a selftest token arrives on in the exec.
pub const TOKEN_FD: RawFd = 3;

/// bwrap's namespace and hygiene flags (§5.1), in order.
pub const BWRAP_NAMESPACE_ARGS: &[&str] =
    &["--unshare-all", "--unshare-user", "--die-with-parent", "--new-session", "--clearenv", "--cap-drop", "ALL"];

/// Default wasm linear memory cap for a plugin.
pub const DEFAULT_MEMORY_LIMIT_MB: u32 = 64;
/// Linear memory cap of the media worker.
pub const MEDIA_MEMORY_LIMIT_MB: u32 = 192;
/// Accepted memory caps (the runtime accepts the same range for `init.memoryLimitMb`).
pub const MEMORY_LIMIT_RANGE: std::ops::RangeInclusive<u32> = 16..=4096;
/// How long `spawn` waits for the exec's `BATHYS-ISOLATION` line.
pub const DEFAULT_START_TIMEOUT: Duration = Duration::from_secs(5);

/// Isolation mode. There is deliberately no "none" (§5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Isolation {
    /// bwrap + Landlock + seccomp.
    Full,
    /// Landlock + seccomp, started directly ("reduced isolation" in health).
    NoBwrap,
}

impl fmt::Display for Isolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Isolation::Full => "full",
            Isolation::NoBwrap => "noBwrap",
        })
    }
}

/// What runs in the sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SandboxKind {
    /// runtime.wasm speaking the §5.2 protocol.
    Plugin,
    /// media.wasm behind the §5.1 media framing, a fresh instance per image (`--media`).
    Media,
}

/// Room above the wasm linear memory cap for the exec itself (§5.1: `MemoryMax` = memory limit
/// + 64M).
pub const CGROUP_HEADROOM_MB: u32 = 64;

/// Limits of the per-sandbox `systemd-run --user --scope` (§5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CgroupLimits {
    /// `MemoryMax=<n>M`.
    pub memory_max_mb: u32,
    /// `MemorySwapMax=<n>M` (0 = no swap).
    pub memory_swap_max_mb: u32,
    /// `CPUQuota=<n>%`.
    pub cpu_quota_percent: u32,
    /// `CPUWeight=<n>`.
    pub cpu_weight: u32,
    /// `IOWeight=<n>`.
    pub io_weight: u32,
    /// `TasksMax=<n>` (a Python backend's scope).
    pub tasks_max: Option<u32>,
}

impl CgroupLimits {
    /// The limits for a sandbox whose linear memory is capped at `memory_limit_mb`:
    /// `MemoryMax` = cap + 64M (plugins 128M, media worker 256M), no swap, `CPUQuota=50%`,
    /// `CPUWeight=20`, `IOWeight=20`.
    pub const fn for_memory_limit(memory_limit_mb: u32) -> CgroupLimits {
        CgroupLimits {
            memory_max_mb: memory_limit_mb + CGROUP_HEADROOM_MB,
            memory_swap_max_mb: 0,
            cpu_quota_percent: 50,
            cpu_weight: 20,
            io_weight: 20,
            tasks_max: None,
        }
    }

    /// A Python backend's scope (§5.1 native mode): `MemoryMax=512M` (its `/tmp` included),
    /// `TasksMax=64`, otherwise a plugin's.
    pub const fn backend() -> CgroupLimits {
        CgroupLimits {
            memory_max_mb: crate::native::BACKEND_MEMORY_MAX_MB,
            tasks_max: Some(crate::native::BACKEND_TASKS_MAX),
            ..CgroupLimits::for_memory_limit(0)
        }
    }

    /// The systemd properties, e.g. `["MemoryMax=128M", "MemorySwapMax=0", "CPUQuota=50%",
    /// "CPUWeight=20", "IOWeight=20"]`.
    pub fn properties(&self) -> Vec<String> {
        let swap = if self.memory_swap_max_mb == 0 { "0".to_owned() } else { format!("{}M", self.memory_swap_max_mb) };
        let mut v = vec![
            format!("MemoryMax={}M", self.memory_max_mb),
            format!("MemorySwapMax={swap}"),
            format!("CPUQuota={}%", self.cpu_quota_percent),
            format!("CPUWeight={}", self.cpu_weight),
            format!("IOWeight={}", self.io_weight),
        ];
        v.extend(self.tasks_max.map(|n| format!("TasksMax={n}")));
        v
    }
}

/// A module precompiled by [`crate::precompile`] (hostd wrote it; the exec loads it only if its
/// SHA-256 matches).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Precompiled {
    /// The `.cwasm` file.
    pub path: PathBuf,
    /// Its SHA-256, lowercase hex.
    pub sha256: String,
}

/// What to launch (§5.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxSpec {
    /// Extracted, read-only package dir -> `/plugin` (media worker: an empty dir).
    pub plugin_dir: PathBuf,
    /// The module -> `/app/runtime.wasm` (media worker: media.wasm).
    pub runtime_wasm: PathBuf,
    /// The bathys-sandbox binary -> `/app/bathys-sandbox`.
    pub exec: PathBuf,
    /// Wasm linear memory cap in MiB: default 64, media worker 192. hostd sends the same value
    /// to the runtime as `init.memoryLimitMb`.
    pub memory_limit_mb: u32,
    /// Full or NoBwrap; never none.
    pub isolation: Isolation,
    /// The precompiled module to load instead of compiling `runtime_wasm` inside the sandbox.
    pub precompiled: Option<Precompiled>,
    /// Plugin runtime or media worker.
    pub kind: SandboxKind,
}

impl SandboxSpec {
    /// A plugin sandbox with the defaults: 64 MiB, Full, no precompiled module, plugin limits.
    pub fn new(plugin_dir: impl Into<PathBuf>, runtime_wasm: impl Into<PathBuf>, exec: impl Into<PathBuf>) -> Self {
        SandboxSpec {
            plugin_dir: plugin_dir.into(),
            runtime_wasm: runtime_wasm.into(),
            exec: exec.into(),
            memory_limit_mb: DEFAULT_MEMORY_LIMIT_MB,
            isolation: Isolation::Full,
            precompiled: None,
            kind: SandboxKind::Plugin,
        }
    }

    /// The limits of this sandbox's scope.
    pub fn cgroup(&self) -> CgroupLimits {
        CgroupLimits::for_memory_limit(self.memory_limit_mb)
    }

    /// The media worker (§5.1): media framing, 192 MiB, so `MemoryMax=256M`.
    pub fn media_worker(
        empty_dir: impl Into<PathBuf>,
        media_wasm: impl Into<PathBuf>,
        exec: impl Into<PathBuf>,
    ) -> Self {
        SandboxSpec {
            memory_limit_mb: MEDIA_MEMORY_LIMIT_MB,
            kind: SandboxKind::Media,
            ..SandboxSpec::new(empty_dir, media_wasm, exec)
        }
    }

    /// Check paths and limits before anything is started.
    pub fn validate(&self) -> Result<(), SpawnError> {
        let bad = |m: String| Err(SpawnError::InvalidSpec(m));
        for (what, p) in [("plugin_dir", &self.plugin_dir), ("runtime_wasm", &self.runtime_wasm), ("exec", &self.exec)]
        {
            if !p.is_absolute() {
                return bad(format!("{what} must be absolute: {}", p.display()));
            }
        }
        if !self.plugin_dir.is_dir() {
            return bad(format!("plugin_dir is not a directory: {}", self.plugin_dir.display()));
        }
        if !self.runtime_wasm.is_file() {
            return bad(format!("runtime_wasm is not a file: {}", self.runtime_wasm.display()));
        }
        if !self.exec.is_file() {
            return bad(format!("exec is not a file: {}", self.exec.display()));
        }
        if !MEMORY_LIMIT_RANGE.contains(&self.memory_limit_mb) {
            return bad(format!("memory_limit_mb {} is outside {MEMORY_LIMIT_RANGE:?}", self.memory_limit_mb));
        }
        if let Some(pre) = &self.precompiled {
            if !pre.path.is_absolute() || !pre.path.is_file() {
                return bad(format!("precompiled module is not an absolute file: {}", pre.path.display()));
            }
            if pre.sha256.len() != 64 || !pre.sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
                return bad("precompiled sha256 must be 64 lowercase hex digits".into());
            }
        }
        Ok(())
    }
}

/// Runs a sandbox inside a transient cgroup scope. Injectable so tests (and systems without a
/// user manager) can replace `systemd-run`.
pub trait ScopeRunner: Send + Sync + fmt::Debug {
    /// The argv prefix that runs the command after it inside a new scope named `unit` with
    /// `limits`, or `Err(reason)` to start without a scope.
    fn prefix(&self, unit: &str, limits: &CgroupLimits) -> Result<Vec<OsString>, String>;
    /// Environment the prefix program needs (the launch otherwise has an empty environment).
    fn env(&self) -> Vec<(OsString, OsString)> {
        Vec::new()
    }
    /// A launch under the prefix ended before the sandbox started; `why` is its first line.
    fn refused(&self, why: &str) {
        let _ = why;
    }
}

/// `systemd-run --user --scope` (the default runner).
#[derive(Debug)]
pub struct SystemdRun {
    program: Option<PathBuf>,
    env: Vec<(OsString, OsString)>,
    refused: Mutex<Option<(Instant, String)>>,
    retry_after: Duration,
}

impl SystemdRun {
    /// `systemd-run` from `PATH`, with this process's `XDG_RUNTIME_DIR` and
    /// `DBUS_SESSION_BUS_ADDRESS` (what it needs to reach the user manager). After a refusal it is
    /// not tried again for 5 minutes.
    pub fn from_env() -> Self {
        SystemdRun::with_program(probe::find_in_path("systemd-run"))
    }

    /// A specific program (`None`: not installed).
    pub fn with_program(program: Option<PathBuf>) -> Self {
        let env = ["XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"]
            .into_iter()
            .filter_map(|k| std::env::var_os(k).map(|v| (OsString::from(k), v)))
            .collect();
        SystemdRun { program, env, refused: Mutex::new(None), retry_after: Duration::from_secs(300) }
    }

    /// The argv for `unit` and `limits` (without the program).
    pub fn args(unit: &str, limits: &CgroupLimits) -> Vec<OsString> {
        let mut v: Vec<OsString> =
            ["--user", "--scope", "--quiet", "--collect"].into_iter().map(OsString::from).collect();
        v.push(format!("--unit={unit}").into());
        v.push("--description=Bathysphere plugin sandbox".into());
        for p in limits.properties() {
            v.push("-p".into());
            v.push(p.into());
        }
        v.push("--".into());
        v
    }
}

impl ScopeRunner for SystemdRun {
    fn prefix(&self, unit: &str, limits: &CgroupLimits) -> Result<Vec<OsString>, String> {
        let Some(program) = &self.program else { return Err("systemd-run not found".into()) };
        if let Some((at, why)) = &*self.refused.lock().expect("refused") {
            if at.elapsed() < self.retry_after {
                return Err(why.clone());
            }
        }
        let mut v = vec![program.clone().into_os_string()];
        v.extend(SystemdRun::args(unit, limits));
        Ok(v)
    }

    fn env(&self) -> Vec<(OsString, OsString)> {
        self.env.clone()
    }

    fn refused(&self, why: &str) {
        *self.refused.lock().expect("refused") = Some((Instant::now(), format!("systemd-run refused: {why}")));
    }
}

/// Never use a scope (cgroup limits off by configuration).
#[derive(Debug, Default, Clone, Copy)]
pub struct NoScope;

impl ScopeRunner for NoScope {
    fn prefix(&self, _unit: &str, _limits: &CgroupLimits) -> Result<Vec<OsString>, String> {
        Err("cgroup scopes disabled".into())
    }
}

/// How to launch (things hostd configures once).
#[derive(Debug, Clone)]
pub struct SpawnOptions {
    /// bwrap binary (`None`: `bwrap` from `PATH`).
    pub bwrap: Option<PathBuf>,
    /// Cgroup scope runner.
    pub scope: Arc<dyn ScopeRunner>,
    /// How long to wait for the exec's isolation line.
    pub start_timeout: Duration,
    /// Probe results to use (`None`: probe at each launch; it is cheap).
    pub probe: Option<HostProbe>,
    /// Pass `--require-landlock` (`None`: whenever the kernel offers Landlock; always for NoBwrap).
    pub require_landlock: Option<bool>,
}

impl Default for SpawnOptions {
    fn default() -> Self {
        SpawnOptions {
            bwrap: None,
            scope: Arc::new(SystemdRun::from_env()),
            start_timeout: DEFAULT_START_TIMEOUT,
            probe: None,
            require_landlock: None,
        }
    }
}

/// Why a sandbox could not be started.
#[derive(Debug, thiserror::Error)]
pub enum SpawnError {
    /// The spec is unusable.
    #[error("invalid sandbox spec: {0}")]
    InvalidSpec(String),
    /// The requested isolation is not available here; nothing was started (fail closed).
    #[error("refusing to start the sandbox: {0}")]
    FailClosed(String),
    /// The process could not be started or ended before announcing its isolation.
    #[error("sandbox did not start ({status}): {stderr}")]
    Launch {
        /// Exit status (or "not started").
        status: String,
        /// The first lines of its stderr.
        stderr: String,
    },
    /// The exec could not apply its isolation (`BATHYS-ISOLATION-FAILED`).
    #[error("sandbox isolation failed: {0}")]
    IsolationFailed(String),
    /// The exec reported weaker isolation than requested; it was killed.
    #[error("sandbox isolation does not match the request: {0}")]
    IsolationMismatch(String),
    /// No isolation line within the start timeout; the process was killed.
    #[error("sandbox did not report its isolation within {0:?}")]
    Timeout(Duration),
    /// A selftest result was missing, malformed or carried the wrong token.
    #[error("selftest failed: {0}")]
    Selftest(String),
    /// A backend's Decky folders are over their quota (§5.5): it is not started.
    #[error("over the quota: {0}")]
    OverQuota(String),
    /// I/O error while launching.
    #[error("sandbox launch I/O error: {0}")]
    Io(#[from] io::Error),
}

/// A running sandbox (§5.1). The first stderr line has been read; everything after it is left in
/// `stderr` for hostd.
#[derive(Debug)]
pub struct SandboxChild {
    /// The runtime's stdin (host → runtime messages).
    pub stdin: ChildStdin,
    /// The runtime's stdout (runtime → host messages).
    pub stdout: ChildStdout,
    /// Diagnostics after the isolation line (`BATHYS-TRAP`, `BATHYS-CRASH`, runtime text).
    pub stderr: ChildStderr,
    pub(crate) child: SandboxProcess,
    /// The isolation this sandbox runs with.
    pub report: IsolationReport,
}

impl SandboxChild {
    /// The pid of the launched process (bwrap's for Full isolation).
    pub fn id(&self) -> u32 {
        self.child.id()
    }
    /// SIGKILL the sandbox (bwrap takes its namespace with it).
    pub fn kill(&mut self) -> io::Result<()> {
        self.child.kill()
    }
    /// Wait for it to exit.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        self.child.wait()
    }
    /// Has it exited?
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }
    /// Wait at most `timeout`.
    pub fn wait_timeout(&mut self, timeout: Duration) -> io::Result<Option<ExitStatus>> {
        self.child.wait_timeout(timeout)
    }
    /// Classify an exit status of this sandbox.
    pub fn exit_kind(&self, status: ExitStatus) -> SandboxExit {
        self.child.exit_kind(status)
    }
    /// Take the pipes apart from the process handle (for reader/writer threads).
    pub fn split(self) -> (ChildStdin, ChildStdout, ChildStderr, SandboxProcess, IsolationReport) {
        (self.stdin, self.stdout, self.stderr, self.child, self.report)
    }
}

/// The process half of a [`SandboxChild`]. Dropping it kills and reaps the sandbox.
#[derive(Debug)]
pub struct SandboxProcess {
    pub(crate) child: Child,
    pub(crate) bwrap: bool,
    pub(crate) status: Option<ExitStatus>,
}

impl SandboxProcess {
    /// The pid of the launched process (bwrap's for Full isolation).
    pub fn id(&self) -> u32 {
        self.child.id()
    }
    /// SIGKILL the sandbox. Killing one that already exited is not an error.
    pub fn kill(&mut self) -> io::Result<()> {
        if self.status.is_some() {
            return Ok(());
        }
        match self.child.kill() {
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => Ok(()),
            r => r,
        }
    }
    /// Wait for it to exit.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        if let Some(s) = self.status {
            return Ok(s);
        }
        let s = self.child.wait()?;
        self.status = Some(s);
        Ok(s)
    }
    /// Has it exited?
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if let Some(s) = self.status {
            return Ok(Some(s));
        }
        let s = self.child.try_wait()?;
        self.status = s;
        Ok(s)
    }
    /// Wait at most `timeout`.
    pub fn wait_timeout(&mut self, timeout: Duration) -> io::Result<Option<ExitStatus>> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(s) = self.try_wait()? {
                return Ok(Some(s));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    /// Classify an exit status of this sandbox.
    pub fn exit_kind(&self, status: ExitStatus) -> SandboxExit {
        SandboxExit::from_status(status, self.bwrap)
    }
}

impl Drop for SandboxProcess {
    fn drop(&mut self) {
        if self.status.is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Start the sandbox described by `spec` with default options (systemd-run scope, bwrap from
/// `PATH`, probes at launch).
pub fn spawn(spec: &SandboxSpec) -> Result<SandboxChild, SpawnError> {
    spawn_with(spec, &SpawnOptions::default())
}

/// Start the sandbox described by `spec`.
pub fn spawn_with(spec: &SandboxSpec, opts: &SpawnOptions) -> Result<SandboxChild, SpawnError> {
    launch(spec, opts, None)
}

/// Extra arguments of a selftest launch (crate-internal; plugin launches never carry these).
pub(crate) struct SelftestLaunch {
    pub mode: String,
    /// Written to a fresh pipe for each attempt; the exec reads it on [`TOKEN_FD`].
    pub payload: Vec<u8>,
}

/// Everything decided before the command line is built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchPlan {
    /// bwrap binary (Full only).
    pub bwrap: Option<PathBuf>,
    /// bwrap understands `--disable-userns` (0.8+).
    pub bwrap_disable_userns: bool,
    /// Pass `--require-landlock`.
    pub require_landlock: bool,
    /// Shared libraries to bind (dynamic exec, Full only).
    pub libs: Vec<PathBuf>,
    /// `--selftest <mode> --token-fd 3`.
    pub selftest: Option<String>,
}

/// The command line of the sandbox (without any scope prefix).
pub fn command_line(spec: &SandboxSpec, plan: &LaunchPlan) -> Vec<OsString> {
    let mut v: Vec<OsString> = Vec::new();
    let (exec, wasm, cwasm, plugin): (OsString, OsString, OsString, OsString) = match spec.isolation {
        Isolation::Full => (APP_EXEC.into(), APP_WASM.into(), APP_CWASM.into(), PLUGIN_MOUNT.into()),
        Isolation::NoBwrap => (
            spec.exec.clone().into(),
            spec.runtime_wasm.clone().into(),
            spec.precompiled.as_ref().map(|p| p.path.clone().into()).unwrap_or_default(),
            spec.plugin_dir.clone().into(),
        ),
    };
    if spec.isolation == Isolation::Full {
        let bwrap = plan.bwrap.clone().unwrap_or_else(|| PathBuf::from("bwrap"));
        v.push(bwrap.into());
        v.extend(BWRAP_NAMESPACE_ARGS.iter().map(OsString::from));
        if plan.bwrap_disable_userns {
            v.push("--disable-userns".into());
        }
        let mut bind = |src: &Path, dst: &OsStr| {
            v.push("--ro-bind".into());
            v.push(src.into());
            v.push(dst.into());
        };
        bind(&spec.exec, OsStr::new(APP_EXEC));
        bind(&spec.runtime_wasm, OsStr::new(APP_WASM));
        if let Some(p) = &spec.precompiled {
            bind(&p.path, OsStr::new(APP_CWASM));
        }
        bind(&spec.plugin_dir, OsStr::new(PLUGIN_MOUNT));
        for l in &plan.libs {
            bind(l, l.as_os_str());
        }
        v.extend(["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--chdir", "/", "--"].map(OsString::from));
    }
    v.push(exec);
    if spec.isolation == Isolation::Full {
        v.push("--bwrap".into());
    }
    if plan.require_landlock {
        v.push("--require-landlock".into());
    }
    v.push("--memory-mb".into());
    v.push(spec.memory_limit_mb.to_string().into());
    v.push("--wasm".into());
    v.push(wasm);
    if let Some(p) = &spec.precompiled {
        v.push("--cwasm".into());
        v.push(cwasm);
        v.push("--cwasm-sha256".into());
        v.push(p.sha256.clone().into());
    }
    v.push("--plugin-dir".into());
    v.push(plugin);
    if spec.kind == SandboxKind::Media && plan.selftest.is_none() {
        v.push("--media".into());
    }
    if let Some(mode) = &plan.selftest {
        v.push("--selftest".into());
        v.push(mode.into());
        v.push("--token-fd".into());
        v.push(TOKEN_FD.to_string().into());
    }
    v
}

/// Does this bwrap know `flag` (`--disable-userns` since 0.8, `--size`)? Read from its `--help`,
/// cached per binary.
pub(crate) fn bwrap_has(bwrap: &Path, flag: &str) -> bool {
    static CACHE: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());
    if let Some((_, help)) = CACHE.lock().expect("bwrap cache").iter().find(|(p, _)| p == bwrap) {
        return help.split_whitespace().any(|w| w == flag);
    }
    let help = Command::new(bwrap)
        .arg("--help")
        .env_clear()
        .stdin(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let has = help.split_whitespace().any(|w| w == flag);
    CACHE.lock().expect("bwrap cache").push((bwrap.to_path_buf(), help));
    has
}

static UNIT_SEQ: AtomicU64 = AtomicU64::new(0);

pub(crate) fn unit_name() -> String {
    let n = UNIT_SEQ.fetch_add(1, Ordering::Relaxed);
    let r = sys::random_hex(3).unwrap_or_else(|_| "000000".into());
    format!("bathys-sandbox-{}-{n}-{r}.scope", std::process::id())
}

/// Outcome of one attempt.
pub(crate) enum Attempt {
    Started(Child, IsolationLine),
    /// Ended (or never started) without an isolation line: maybe the scope wrapper refused.
    NoStart {
        status: String,
        stderr: String,
    },
}

/// A pipe holding `payload`, write end closed (the payload must fit in the pipe buffer).
pub(crate) fn payload_pipe(payload: &[u8]) -> io::Result<OwnedFd> {
    use std::os::fd::FromRawFd;
    if payload.len() > 16 * 1024 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "selftest payload too large"));
    }
    let mut fds = [0; 2];
    // SAFETY: valid array of two ints.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fresh fds owned from here on.
    let (r, w) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    sys::write_all(w.as_raw_fd(), payload)?;
    Ok(r)
}

/// Mark every fd from 3 up close-on-exec (in the child, between fork and exec), so the sandbox
/// starts with only 0–2 (§5.1). `CLOSE_RANGE_CLOEXEC` keeps std's own exec-error pipe working.
fn cloexec_from_3() -> io::Result<()> {
    const CLOSE_RANGE_CLOEXEC: libc::c_uint = 1 << 2;
    // SAFETY: close_range only changes fd flags.
    let r = unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, CLOSE_RANGE_CLOEXEC) };
    if r == 0 {
        return Ok(());
    }
    // Kernels before 5.11: mark them one by one.
    // SAFETY: sysconf has no preconditions.
    let max = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) }.clamp(1024, 65_536) as libc::c_int;
    for fd in 3..max {
        // SAFETY: fcntl on fd numbers that may not be open is harmless.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    Ok(())
}

/// Start `argv` with `env` and wait for its isolation line. `payload`: a selftest token, on fd 3.
/// `keep`: descriptors the launch passes on by number (native mode's binds); every other one from
/// 3 up is closed on exec.
pub(crate) fn attempt(
    argv: &[OsString],
    env: &[(OsString, OsString)],
    payload: Option<&[u8]>,
    timeout: Duration,
    new_session: bool,
    keep: &[RawFd],
) -> Result<Attempt, SpawnError> {
    let token = payload.map(payload_pipe).transpose()?;
    let keep = keep.to_vec();
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let raw_token = token.as_ref().map(|fd| fd.as_raw_fd());
    // SAFETY: only async-signal-safe calls (close_range, fcntl, dup2, setsid) run between fork
    // and exec.
    unsafe {
        cmd.pre_exec(move || {
            cloexec_from_3()?;
            for &fd in &keep {
                sys::clear_cloexec(fd)?;
            }
            if let Some(raw) = raw_token {
                if raw == TOKEN_FD {
                    sys::clear_cloexec(TOKEN_FD)?;
                } else if libc::dup2(raw, TOKEN_FD) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            if new_session && libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let spawned = cmd.spawn();
    drop(token);
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            return Ok(Attempt::NoStart {
                status: "not started".into(),
                stderr: format!("{}: {e}", argv[0].to_string_lossy()),
            })
        }
    };
    let stderr = child.stderr.as_ref().expect("piped stderr");
    let deadline = Instant::now() + timeout;
    let mut early: Vec<String> = Vec::new();
    loop {
        let line = match sys::read_line(stderr.as_fd(), deadline, 16 * 1024) {
            Ok(l) => l,
            Err(e) => {
                kill_reap(&mut child);
                return Err(e.into());
            }
        };
        match line {
            sys::LineRead::Line(bytes) => {
                let s = String::from_utf8_lossy(&bytes).into_owned();
                match parse_stderr_line(&s) {
                    StderrLine::Isolation(l) => return Ok(Attempt::Started(child, l)),
                    StderrLine::IsolationFailed(why) => {
                        let why = why.to_owned();
                        kill_reap(&mut child);
                        return Err(SpawnError::IsolationFailed(why));
                    }
                    StderrLine::Malformed(l) => {
                        let l = l.to_owned();
                        kill_reap(&mut child);
                        return Err(SpawnError::IsolationMismatch(format!("malformed isolation line: {l}")));
                    }
                    _ => {
                        if early.len() < 16 {
                            early.push(s);
                        }
                    }
                }
            }
            sys::LineRead::TooLong => {
                if early.len() < 16 {
                    early.push("(over-long line)".into());
                }
            }
            sys::LineRead::Eof(rest) => {
                if !rest.is_empty() {
                    early.push(String::from_utf8_lossy(&rest).into_owned());
                }
                let status = child.wait().map(|s| s.to_string()).unwrap_or_else(|e| e.to_string());
                return Ok(Attempt::NoStart { status, stderr: early.join("\n") });
            }
            sys::LineRead::Timeout(_) => {
                kill_reap(&mut child);
                return Err(SpawnError::Timeout(timeout));
            }
        }
    }
}

pub(crate) fn kill_reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn compose_reason(probe: &HostProbe, isolation: Isolation, landlock: bool, cgroup: &Result<(), String>) -> String {
    let mut parts = Vec::new();
    if isolation == Isolation::NoBwrap {
        parts.push("reduced isolation: started without bwrap".to_owned());
    }
    if !landlock {
        parts.push("reduced isolation (no Landlock)".to_owned());
    }
    if let Err(why) = cgroup {
        parts.push(format!("no cgroup limits: {why}"));
    }
    parts.push(probe.summary());
    parts.join("; ")
}

pub(crate) fn launch(
    spec: &SandboxSpec,
    opts: &SpawnOptions,
    selftest: Option<SelftestLaunch>,
) -> Result<SandboxChild, SpawnError> {
    spec.validate()?;
    let probe = opts.probe.clone().unwrap_or_else(probe::probe);
    // §5.1: required whenever the probe found Landlock, and always for NoBwrap.
    let mut require_landlock = opts.require_landlock.unwrap_or(probe.landlock_listed() || probe.landlock_abi.is_some());
    let mut plan =
        LaunchPlan { bwrap: None, bwrap_disable_userns: false, require_landlock, libs: Vec::new(), selftest: None };
    match spec.isolation {
        Isolation::NoBwrap => {
            if probe.landlock_abi.is_none() {
                return Err(SpawnError::FailClosed(
                    "NoBwrap isolation needs Landlock, which this kernel does not offer".into(),
                ));
            }
            require_landlock = true;
        }
        Isolation::Full => {
            let bwrap = match &opts.bwrap {
                Some(b) => b.clone(),
                None => probe::find_in_path("bwrap")
                    .ok_or_else(|| SpawnError::FailClosed("bwrap not found in PATH".into()))?,
            };
            plan.bwrap_disable_userns = bwrap_has(&bwrap, "--disable-userns");
            plan.bwrap = Some(bwrap);
            plan.libs = crate::elf::needed_binds(&spec.exec).map_err(SpawnError::InvalidSpec)?;
        }
    }
    plan.require_landlock = require_landlock;
    plan.selftest = selftest.as_ref().map(|s| s.mode.clone());
    let token = selftest.as_ref().map(|s| s.payload.as_slice());
    let inner = command_line(spec, &plan);

    let unit = unit_name();
    let mut cgroup: Result<(), String> = Ok(());
    let mut started = None;
    // Set when the scoped launch ended early: blamed on the scope only if the plain launch works.
    let mut scope_failure: Option<(String, String)> = None;
    let new_session = spec.isolation == Isolation::NoBwrap;
    match opts.scope.prefix(&unit, &spec.cgroup()) {
        Ok(prefix) => {
            let mut argv = prefix;
            argv.extend(inner.iter().cloned());
            match attempt(&argv, &opts.scope.env(), token, opts.start_timeout, new_session, &[])? {
                Attempt::Started(c, l) => started = Some((c, l)),
                Attempt::NoStart { status, stderr } => {
                    let first = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_owned();
                    let why = if first.is_empty() { format!("scope launch ended ({status})") } else { first };
                    cgroup = Err(why.clone());
                    scope_failure = Some((why, stderr));
                }
            }
        }
        Err(why) => cgroup = Err(why),
    }
    let (child, line) = match started {
        Some(s) => s,
        None => match attempt(&inner, &[], token, opts.start_timeout, new_session, &[])? {
            Attempt::Started(c, l) => {
                if let Some((why, _)) = &scope_failure {
                    opts.scope.refused(why);
                }
                (c, l)
            }
            Attempt::NoStart { status, stderr } => {
                let stderr = match scope_failure {
                    Some((_, scoped)) if scoped != stderr => format!("{stderr}\n(under the scope: {scoped})"),
                    _ => stderr,
                };
                return Err(SpawnError::Launch { status, stderr });
            }
        },
    };
    let mut child = SandboxProcess { child, bwrap: spec.isolation == Isolation::Full, status: None };

    // Fail closed: the exec must report at least what was asked for.
    let mismatch = if spec.isolation == Isolation::Full && !line.bwrap {
        Some("bwrap requested but the exec is not in a new user namespace")
    } else if spec.isolation == Isolation::NoBwrap && line.bwrap {
        Some("NoBwrap requested but the exec reports bwrap")
    } else if !line.seccomp {
        Some("seccomp is not installed")
    } else if require_landlock && line.landlock_abi.is_none() {
        Some("Landlock required but not enforced")
    } else {
        None
    };
    if let Some(m) = mismatch {
        let _ = child.kill();
        let _ = child.wait();
        return Err(SpawnError::IsolationMismatch(m.into()));
    }
    let reason = compose_reason(&probe, spec.isolation, line.landlock_abi.is_some(), &cgroup);
    let report = IsolationReport::from_line(line, cgroup.is_ok(), Some(reason));
    let c = &mut child.child;
    let (stdin, stdout, stderr) =
        (c.stdin.take().expect("piped"), c.stdout.take().expect("piped"), c.stderr.take().expect("piped"));
    Ok(SandboxChild { stdin, stdout, stderr, child, report })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(iso: Isolation) -> SandboxSpec {
        SandboxSpec {
            isolation: iso,
            ..SandboxSpec::new("/pkg/x/1.0.0", "/p/share/runtime.wasm", "/p/bin/bathys-sandbox")
        }
    }

    fn strs(v: &[OsString]) -> Vec<&str> {
        v.iter().map(|s| s.to_str().unwrap()).collect()
    }

    #[test]
    fn bwrap_flags_come_from_its_help() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let fake = d.path().join("bwrap");
        std::fs::write(&fake, "#!/bin/sh\necho '    --disable-userns   Disable'\necho '    --size BYTES   Set size'\n")
            .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(bwrap_has(&fake, "--disable-userns") && bwrap_has(&fake, "--size"));
        assert!(!bwrap_has(&fake, "--disable") && !bwrap_has(&d.path().join("missing"), "--size"));
    }

    #[test]
    fn full_command_line_matches_the_spec() {
        let plan = LaunchPlan {
            bwrap: Some("/usr/bin/bwrap".into()),
            bwrap_disable_userns: true,
            require_landlock: true,
            libs: vec![],
            selftest: None,
        };
        let v = command_line(&spec(Isolation::Full), &plan);
        assert_eq!(
            strs(&v),
            [
                "/usr/bin/bwrap",
                "--unshare-all",
                "--unshare-user",
                "--die-with-parent",
                "--new-session",
                "--clearenv",
                "--cap-drop",
                "ALL",
                "--disable-userns",
                "--ro-bind",
                "/p/bin/bathys-sandbox",
                "/app/bathys-sandbox",
                "--ro-bind",
                "/p/share/runtime.wasm",
                "/app/runtime.wasm",
                "--ro-bind",
                "/pkg/x/1.0.0",
                "/plugin",
                "--proc",
                "/proc",
                "--dev",
                "/dev",
                "--tmpfs",
                "/tmp",
                "--chdir",
                "/",
                "--",
                "/app/bathys-sandbox",
                "--bwrap",
                "--require-landlock",
                "--memory-mb",
                "64",
                "--wasm",
                "/app/runtime.wasm",
                "--plugin-dir",
                "/plugin",
            ]
        );
        // Nothing from the host besides the three binds (and libs) ever appears as a bind source.
        assert!(!v.iter().any(|a| a == "/home" || a == "/run" || a == "/tmp/.X11-unix"));
    }

    #[test]
    fn full_command_line_with_cwasm_libs_and_selftest() {
        let mut s = spec(Isolation::Full);
        s.memory_limit_mb = 192;
        s.precompiled = Some(Precompiled { path: "/c/runtime-x.cwasm".into(), sha256: "ab".repeat(32) });
        let plan = LaunchPlan {
            bwrap: Some("/usr/bin/bwrap".into()),
            bwrap_disable_userns: false,
            require_landlock: false,
            libs: vec!["/lib64/ld-linux-x86-64.so.2".into()],
            selftest: Some("escape".into()),
        };
        let v = command_line(&s, &plan);
        let s = strs(&v);
        let pos = |x: &str| s.iter().position(|a| *a == x).unwrap();
        assert!(!s.contains(&"--disable-userns"));
        assert_eq!(&s[pos("/c/runtime-x.cwasm") + 1], &"/app/runtime.cwasm");
        assert_eq!(&s[pos("/lib64/ld-linux-x86-64.so.2") - 1], &"--ro-bind");
        assert_eq!(s[pos("/lib64/ld-linux-x86-64.so.2") + 1], "/lib64/ld-linux-x86-64.so.2");
        let tail = &s[pos("/app/bathys-sandbox") + 1..];
        let tail = &tail[tail.iter().position(|a| *a == "/app/bathys-sandbox").unwrap() + 1..];
        assert_eq!(
            tail,
            [
                "--bwrap",
                "--memory-mb",
                "192",
                "--wasm",
                "/app/runtime.wasm",
                "--cwasm",
                "/app/runtime.cwasm",
                "--cwasm-sha256",
                &"ab".repeat(32),
                "--plugin-dir",
                "/plugin",
                "--selftest",
                "escape",
                "--token-fd",
                "3",
            ]
        );
    }

    #[test]
    fn nobwrap_command_line_uses_host_paths() {
        let plan = LaunchPlan {
            bwrap: None,
            bwrap_disable_userns: false,
            require_landlock: true,
            libs: vec![],
            selftest: None,
        };
        let v = command_line(&spec(Isolation::NoBwrap), &plan);
        assert_eq!(
            strs(&v),
            [
                "/p/bin/bathys-sandbox",
                "--require-landlock",
                "--memory-mb",
                "64",
                "--wasm",
                "/p/share/runtime.wasm",
                "--plugin-dir",
                "/pkg/x/1.0.0",
            ]
        );
        let media = SandboxSpec { isolation: Isolation::NoBwrap, ..SandboxSpec::media_worker("/e", "/m.wasm", "/x") };
        let v = command_line(&media, &plan);
        assert_eq!(strs(&v)[1..4], ["--require-landlock", "--memory-mb", "192"]);
        assert_eq!(v.last().unwrap(), "--media");
        let mut plan = plan;
        plan.selftest = Some("escape".into());
        assert!(!command_line(&media, &plan).iter().any(|a| a == "--media"), "selftests never run in media mode");
    }

    #[test]
    fn systemd_run_arguments() {
        let a = SystemdRun::args("bathys-sandbox-1-0-abc.scope", &CgroupLimits::for_memory_limit(64));
        assert_eq!(
            strs(&a),
            [
                "--user",
                "--scope",
                "--quiet",
                "--collect",
                "--unit=bathys-sandbox-1-0-abc.scope",
                "--description=Bathysphere plugin sandbox",
                "-p",
                "MemoryMax=128M",
                "-p",
                "MemorySwapMax=0",
                "-p",
                "CPUQuota=50%",
                "-p",
                "CPUWeight=20",
                "-p",
                "IOWeight=20",
                "--",
            ]
        );
        assert_eq!(CgroupLimits::for_memory_limit(192).properties()[0], "MemoryMax=256M");
        let r = SystemdRun::with_program(None);
        assert_eq!(r.prefix("u", &CgroupLimits::for_memory_limit(64)).unwrap_err(), "systemd-run not found");
        let r = SystemdRun::with_program(Some("/usr/bin/systemd-run".into()));
        assert_eq!(r.prefix("u", &CgroupLimits::for_memory_limit(64)).unwrap()[0], "/usr/bin/systemd-run");
        r.refused("Failed to connect to bus: No medium found");
        assert_eq!(
            r.prefix("u", &CgroupLimits::for_memory_limit(64)).unwrap_err(),
            "systemd-run refused: Failed to connect to bus: No medium found"
        );
        assert!(NoScope.prefix("u", &CgroupLimits::for_memory_limit(64)).is_err());
    }

    #[test]
    fn unit_names_are_unique_and_valid() {
        let a = unit_name();
        let b = unit_name();
        assert_ne!(a, b);
        assert!(a.ends_with(".scope"));
        assert!(a.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.:@".contains(&c)), "{a}");
    }

    #[test]
    fn spec_validation() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("f");
        std::fs::write(&f, b"x").unwrap();
        let ok = SandboxSpec::new(d.path(), &f, &f);
        ok.validate().unwrap();
        let mut s = ok.clone();
        s.plugin_dir = "rel".into();
        assert!(matches!(s.validate(), Err(SpawnError::InvalidSpec(m)) if m.contains("absolute")));
        let mut s = ok.clone();
        s.memory_limit_mb = 8;
        assert!(s.validate().is_err());
        let mut s = ok.clone();
        s.runtime_wasm = d.path().to_path_buf();
        assert!(s.validate().is_err());
        let mut s = ok.clone();
        s.precompiled = Some(Precompiled { path: f.clone(), sha256: "AB".repeat(32) });
        assert!(s.validate().is_err(), "uppercase hex is refused");
        s.precompiled = Some(Precompiled { path: f.clone(), sha256: "ab".repeat(32) });
        s.validate().unwrap();
        let m = SandboxSpec::media_worker(d.path(), &f, &f);
        assert_eq!((m.memory_limit_mb, m.kind, m.cgroup().memory_max_mb), (192, SandboxKind::Media, 256));
        assert_eq!(ok.cgroup().memory_max_mb, 128);
    }

    #[test]
    fn reasons_name_degradations_first() {
        let p = crate::probe::probe_with(&crate::probe::ProbePaths::under(Path::new("/nonexistent")), Some(7));
        let r = compose_reason(&p, Isolation::NoBwrap, true, &Err("systemd-run not found".into()));
        assert!(
            r.starts_with("reduced isolation: started without bwrap; no cgroup limits: systemd-run not found; userns:"),
            "{r}"
        );
        let r = compose_reason(&p, Isolation::Full, true, &Ok(()));
        assert!(r.starts_with("userns:"), "{r}");
        let r = compose_reason(&p, Isolation::Full, false, &Ok(()));
        assert!(r.starts_with("reduced isolation (no Landlock); userns:"), "{r}");
    }

    #[test]
    fn nobwrap_without_landlock_fails_closed() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("f");
        std::fs::write(&f, b"x").unwrap();
        let s = SandboxSpec { isolation: Isolation::NoBwrap, ..SandboxSpec::new(d.path(), &f, &f) };
        let p = crate::probe::probe_with(&crate::probe::ProbePaths::under(d.path()), None);
        let opts = SpawnOptions { probe: Some(p), scope: Arc::new(NoScope), ..SpawnOptions::default() };
        assert!(matches!(spawn_with(&s, &opts), Err(SpawnError::FailClosed(_))));
    }
}
