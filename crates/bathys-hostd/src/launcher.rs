// SPDX-License-Identifier: GPL-2.0-or-later
//! Starting plugin runtimes (architect-owned; used by M1).
//!
//! [`RuntimeLauncher`] starts one runtime process for a plugin and hands back its stdio pipes.
//! Two implementations:
//! - [`SandboxLauncher`] (production, always used by `HostConfig::from_env`): §5.1 through
//!   `bathys_sandbox::spawn_with`, bwrap + Landlock + seccomp + a cgroup scope, runtime.wasm
//!   precompiled once into `cache/modules/`. Isolation is chosen once (Full, else NoBwrap, else
//!   refuse: fail closed). bathys-sandbox requires spawning from a long-lived thread (bwrap's
//!   `--die-with-parent` and `PR_SET_PDEATHSIG` fire when the spawning *thread* exits), so every
//!   spawn runs on one dedicated spawner thread that lives as long as the launcher.
//! - [`NativeLauncher`] (tests and development only): the native `bathys-runtime` binary with an
//!   empty environment and no isolation. It refuses to run unless the paths are isolated
//!   (`BATHYS_HOME`), so it can never be used for a real install.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::{mpsc, Arc, Mutex};

use async_trait::async_trait;
use tokio::sync::oneshot;

use bathys_proto::api::KernelHealth;
use bathys_proto::paths::Paths;
use bathys_sandbox::{
    probe, BackendSpec, HostProbe, Isolation, IsolationReport, Precompiled, SandboxExit, SandboxSpec, SpawnOptions,
};

use crate::types::PluginId;

/// What to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    /// The plugin (for logs and scope names).
    pub plugin: PluginId,
    /// The extracted, read-only package directory (mounted at `/plugin`).
    pub package_dir: PathBuf,
    /// Wasm linear-memory cap in MiB (default [`bathys_sandbox::DEFAULT_MEMORY_LIMIT_MB`]); also
    /// sent to the runtime as `init.memoryLimitMb`.
    pub memory_limit_mb: u32,
}

impl LaunchSpec {
    /// A spec with the default memory limit.
    pub fn new(plugin: PluginId, package_dir: PathBuf) -> LaunchSpec {
        LaunchSpec { plugin, package_dir, memory_limit_mb: bathys_sandbox::DEFAULT_MEMORY_LIMIT_MB }
    }
}

/// Why a runtime could not be started.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LaunchError {
    /// No acceptable isolation on this device (fail closed, §5.1): nothing was started. The
    /// plugin cannot run; health shows why. Not a crash.
    #[error("no sandbox available: {0}")]
    Unavailable(String),
    /// The launch itself failed (counts as a crash for backoff, §4).
    #[error("runtime launch failed: {0}")]
    Failed(String),
    /// A backend's Decky folders are over their quota (§5.5): it is not started.
    #[error("{0}")]
    OverQuota(String),
}

/// The process half of a started runtime.
pub trait RuntimeChild: Send + fmt::Debug {
    /// Pid of the launched process.
    fn id(&self) -> u32;
    /// SIGKILL it (no error if it already exited).
    fn kill(&mut self) -> io::Result<()>;
    /// Non-blocking exit check.
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>>;
    /// Blocking wait (call from `spawn_blocking`).
    fn wait(&mut self) -> io::Result<ExitStatus>;
    /// Classify an exit status (§5.1 exit codes, bwrap's `128 + n` for signals).
    fn exit_kind(&self, status: ExitStatus) -> SandboxExit;
}

/// A started runtime. The pipes are blocking std handles; wrap them with
/// `tokio::process::ChildStdin::from_std` etc. or drive them from dedicated threads.
#[derive(Debug)]
pub struct RuntimeProcess {
    /// Host → runtime messages (§5.2).
    pub stdin: ChildStdin,
    /// Runtime → host messages.
    pub stdout: ChildStdout,
    /// Diagnostics (`BATHYS-TRAP`, `BATHYS-CRASH`, …; parse with
    /// `bathys_sandbox::parse_stderr_line`).
    pub stderr: ChildStderr,
    /// The process. Dropping it kills and reaps the runtime.
    pub child: Box<dyn RuntimeChild>,
    /// The isolation it runs with (`None` for [`NativeLauncher`]).
    pub isolation: Option<IsolationReport>,
}

/// Which launcher a host uses (health reports reduced isolation for `Native`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherKind {
    /// [`SandboxLauncher`].
    Sandbox,
    /// [`NativeLauncher`] (tests only).
    Native,
}

/// Starts plugin runtimes.
#[async_trait]
pub trait RuntimeLauncher: Send + Sync + fmt::Debug {
    /// Start a runtime for `spec`. Returns once the process runs (for the sandbox: once the exec
    /// announced its isolation). The caller sends `init` first (§5.2).
    async fn launch(&self, spec: &LaunchSpec) -> Result<RuntimeProcess, LaunchError>;
    /// Start a plugin's Python backend (§5.1 native mode, §5.5) for `spec`, whose `exec`, `python` and `bridge` are
    /// the launcher's own. Only the sandbox launcher can (fail closed).
    async fn launch_backend(&self, spec: BackendSpec) -> Result<RuntimeProcess, LaunchError> {
        let _ = spec;
        Err(LaunchError::Unavailable("Python backends run only in the sandbox".into()))
    }
    /// Kernel probes for `health.kernel` (§8.2).
    fn kernel(&self) -> KernelHealth;
    /// Which launcher this is.
    fn kind(&self) -> LauncherKind;
}

fn kernel_health(p: &HostProbe) -> KernelHealth {
    KernelHealth {
        landlock_abi: p.landlock_abi,
        lsm: p.lsm.clone().unwrap_or_default(),
        userns: p.userns_allowed().is_ok(),
    }
}

// ---------------------------------------------------------------------------------------------
// SandboxLauncher
// ---------------------------------------------------------------------------------------------

type SpawnReply = oneshot::Sender<Result<RuntimeProcess, LaunchError>>;

/// A runtime or a backend to start.
enum Spawn {
    Runtime(LaunchSpec),
    Backend(Box<BackendSpec>),
}

struct SpawnJob {
    spec: Spawn,
    reply: SpawnReply,
}

/// Lazily decided isolation and precompiled module (decided on the spawner thread).
#[derive(Debug, Default)]
struct Prepared {
    isolation: Option<Result<Isolation, String>>,
    precompiled: Option<Precompiled>,
}

/// Production launcher (§5.1).
#[derive(Debug)]
pub struct SandboxLauncher {
    jobs: Mutex<mpsc::Sender<SpawnJob>>,
    probe: HostProbe,
}

#[derive(Debug)]
struct SandboxChildHandle(bathys_sandbox::SandboxProcess);

impl RuntimeChild for SandboxChildHandle {
    fn id(&self) -> u32 {
        self.0.id()
    }
    fn kill(&mut self) -> io::Result<()> {
        self.0.kill()
    }
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.0.try_wait()
    }
    fn wait(&mut self) -> io::Result<ExitStatus> {
        self.0.wait()
    }
    fn exit_kind(&self, status: ExitStatus) -> SandboxExit {
        self.0.exit_kind(status)
    }
}

/// Where the sandbox launcher finds its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxFiles {
    /// `$prefix/bin/bathys-sandbox`.
    pub exec: PathBuf,
    /// `runtime.wasm`.
    pub runtime_wasm: PathBuf,
    /// Precompiled-module cache (`cache/modules`).
    pub cache_dir: PathBuf,
    /// bwrap (`None`: from `PATH`).
    pub bwrap: Option<PathBuf>,
    /// The Python backends' interpreter (`Paths::python`, §2).
    pub python: PathBuf,
    /// The backend bridge and the `decky` stand-ins (`share/bathysphere/decky`, §2).
    pub bridge: PathBuf,
}

impl SandboxFiles {
    /// The installed locations for `paths`.
    pub fn from_paths(paths: &Paths) -> SandboxFiles {
        SandboxFiles {
            exec: paths.bin("bathys-sandbox"),
            runtime_wasm: paths.runtime_wasm.clone(),
            cache_dir: paths.cache_dir.join("modules"),
            bwrap: probe::find_in_path("bwrap"),
            python: paths.python.clone(),
            bridge: paths.share_dir().join("decky"),
        }
    }
}

impl SandboxLauncher {
    /// A launcher for `files` with the default spawn options (systemd-run scopes).
    pub fn new(files: SandboxFiles) -> io::Result<SandboxLauncher> {
        SandboxLauncher::with_options(files, SpawnOptions::default())
    }

    /// A launcher with explicit spawn options (tests pass `NoScope`).
    pub fn with_options(files: SandboxFiles, mut opts: SpawnOptions) -> io::Result<SandboxLauncher> {
        let host = probe::probe();
        opts.probe = Some(host.clone());
        if opts.bwrap.is_none() {
            opts.bwrap.clone_from(&files.bwrap);
        }
        let (tx, rx) = mpsc::channel::<SpawnJob>();
        std::thread::Builder::new().name("bathys-spawner".into()).spawn(move || spawner(files, opts, rx))?;
        Ok(SandboxLauncher { jobs: Mutex::new(tx), probe: host })
    }
}

/// The spawner thread: decides isolation once, precompiles once, then spawns every sandbox.
fn spawner(files: SandboxFiles, opts: SpawnOptions, rx: mpsc::Receiver<SpawnJob>) {
    let mut prep = Prepared::default();
    while let Ok(job) = rx.recv() {
        let r = match job.spec {
            Spawn::Runtime(spec) => spawn_one(&files, &opts, &mut prep, &spec),
            Spawn::Backend(spec) => spawn_backend(&files, &opts, *spec),
        };
        let _ = job.reply.send(r);
    }
}

/// A backend (§5.5): unavailable without the interpreter and the bridge, or when the native sandbox cannot run here.
fn spawn_backend(files: &SandboxFiles, opts: &SpawnOptions, spec: BackendSpec) -> Result<RuntimeProcess, LaunchError> {
    for (what, p) in [("the Python runtime", &files.python), ("the Decky bridge", &files.bridge)] {
        if !p.exists() {
            return Err(LaunchError::Unavailable(format!("{what} is not installed at {}", p.display())));
        }
    }
    let spec =
        BackendSpec { exec: files.exec.clone(), python: files.python.clone(), bridge: files.bridge.clone(), ..spec };
    let child = bathys_sandbox::native::spawn_backend(&spec, opts).map_err(|e| match e {
        bathys_sandbox::SpawnError::FailClosed(m) | bathys_sandbox::SpawnError::InvalidSpec(m) => {
            LaunchError::Unavailable(m)
        }
        bathys_sandbox::SpawnError::OverQuota(m) => LaunchError::OverQuota(m),
        other => LaunchError::Failed(other.to_string()),
    })?;
    let (stdin, stdout, stderr, process, report) = child.split();
    Ok(RuntimeProcess { stdin, stdout, stderr, child: Box::new(SandboxChildHandle(process)), isolation: Some(report) })
}

fn spawn_one(
    files: &SandboxFiles,
    opts: &SpawnOptions,
    prep: &mut Prepared,
    spec: &LaunchSpec,
) -> Result<RuntimeProcess, LaunchError> {
    let isolation = prep
        .isolation
        .get_or_insert_with(|| {
            let host = opts.probe.clone().unwrap_or_else(probe::probe);
            let bwrap = match &opts.bwrap {
                Some(b) => probe::check_bwrap(b, &files.exec),
                None => Err("bwrap not found".to_owned()),
            };
            let choice = host.choose(&bwrap);
            match &choice {
                Ok(i) => tracing::info!(isolation = ?i, "sandbox isolation chosen"),
                Err(e) => tracing::error!(error = %e, "no sandbox isolation available; plugins cannot run"),
            }
            choice
        })
        .clone()
        .map_err(LaunchError::Unavailable)?;
    if prep.precompiled.is_none() {
        match bathys_sandbox::precompile(&files.exec, &files.runtime_wasm, &files.cache_dir) {
            Ok(p) => prep.precompiled = Some(p),
            // Without a cached module each sandbox compiles runtime.wasm itself (slower, same
            // isolation); retried on the next launch.
            Err(e) => tracing::warn!(error = %e, "could not precompile runtime.wasm"),
        }
    }
    let sspec = SandboxSpec {
        isolation,
        memory_limit_mb: spec.memory_limit_mb,
        precompiled: prep.precompiled.clone(),
        ..SandboxSpec::new(&spec.package_dir, &files.runtime_wasm, &files.exec)
    };
    let child = bathys_sandbox::spawn_with(&sspec, opts).map_err(|e| match e {
        bathys_sandbox::SpawnError::FailClosed(m) => LaunchError::Unavailable(m),
        other => LaunchError::Failed(other.to_string()),
    })?;
    let (stdin, stdout, stderr, process, report) = child.split();
    Ok(RuntimeProcess { stdin, stdout, stderr, child: Box::new(SandboxChildHandle(process)), isolation: Some(report) })
}

impl SandboxLauncher {
    async fn spawn(&self, spec: Spawn) -> Result<RuntimeProcess, LaunchError> {
        let (reply, rx) = oneshot::channel();
        self.jobs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .send(SpawnJob { spec, reply })
            .map_err(|_| LaunchError::Failed("spawner thread is gone".into()))?;
        rx.await.map_err(|_| LaunchError::Failed("spawner thread is gone".into()))?
    }
}

#[async_trait]
impl RuntimeLauncher for SandboxLauncher {
    async fn launch(&self, spec: &LaunchSpec) -> Result<RuntimeProcess, LaunchError> {
        self.spawn(Spawn::Runtime(spec.clone())).await
    }

    async fn launch_backend(&self, spec: BackendSpec) -> Result<RuntimeProcess, LaunchError> {
        self.spawn(Spawn::Backend(Box::new(spec))).await
    }

    fn kernel(&self) -> KernelHealth {
        kernel_health(&self.probe)
    }

    fn kind(&self) -> LauncherKind {
        LauncherKind::Sandbox
    }
}

// ---------------------------------------------------------------------------------------------
// NativeLauncher (tests only)
// ---------------------------------------------------------------------------------------------

/// The native `bathys-runtime` binary, unsandboxed. Tests and development only.
#[derive(Debug, Clone)]
pub struct NativeLauncher {
    bin: PathBuf,
}

#[derive(Debug)]
struct NativeChild {
    child: Child,
    done: Option<ExitStatus>,
}

impl RuntimeChild for NativeChild {
    fn id(&self) -> u32 {
        self.child.id()
    }
    fn kill(&mut self) -> io::Result<()> {
        if self.done.is_some() {
            return Ok(());
        }
        match self.child.kill() {
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => Ok(()),
            r => r,
        }
    }
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.done.is_none() {
            self.done = self.child.try_wait()?;
        }
        Ok(self.done)
    }
    fn wait(&mut self) -> io::Result<ExitStatus> {
        if let Some(s) = self.done {
            return Ok(s);
        }
        let s = self.child.wait()?;
        self.done = Some(s);
        Ok(s)
    }
    fn exit_kind(&self, status: ExitStatus) -> SandboxExit {
        SandboxExit::from_status(status, false)
    }
}

impl Drop for NativeChild {
    fn drop(&mut self) {
        if self.done.is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

impl NativeLauncher {
    /// A launcher for the native runtime binary at `bin`. Refused (fail closed) unless `paths`
    /// are isolated (`BATHYS_HOME`), so a real install can never run plugins unsandboxed.
    pub fn new(bin: impl Into<PathBuf>, paths: &Paths) -> Result<NativeLauncher, LaunchError> {
        if !paths.isolated {
            return Err(LaunchError::Unavailable("the native runtime is for tests under BATHYS_HOME only".into()));
        }
        let bin = bin.into();
        if !bin.is_file() {
            return Err(LaunchError::Unavailable(format!("native runtime {} not found", bin.display())));
        }
        Ok(NativeLauncher { bin })
    }

    /// The binary.
    pub fn bin(&self) -> &Path {
        &self.bin
    }
}

#[async_trait]
impl RuntimeLauncher for NativeLauncher {
    async fn launch(&self, spec: &LaunchSpec) -> Result<RuntimeProcess, LaunchError> {
        let mut child = Command::new(&self.bin)
            .arg("--plugin-dir")
            .arg(&spec.package_dir)
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| LaunchError::Failed(format!("{}: {e}", self.bin.display())))?;
        let (Some(stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill();
            return Err(LaunchError::Failed("missing stdio pipes".into()));
        };
        Ok(RuntimeProcess {
            stdin,
            stdout,
            stderr,
            child: Box::new(NativeChild { child, done: None }),
            isolation: None,
        })
    }

    fn kernel(&self) -> KernelHealth {
        kernel_health(&probe::probe())
    }

    fn kind(&self) -> LauncherKind {
        LauncherKind::Native
    }
}

/// A launcher that refuses every launch (fail closed) with `why`. Used when no sandbox exec or
/// runtime module is installed, so hostd still starts and health shows the reason.
#[derive(Debug, Clone)]
pub struct RefusingLauncher {
    why: String,
}

impl RefusingLauncher {
    /// Refuse with `why`.
    pub fn new(why: impl Into<String>) -> RefusingLauncher {
        RefusingLauncher { why: why.into() }
    }
}

#[async_trait]
impl RuntimeLauncher for RefusingLauncher {
    async fn launch(&self, _spec: &LaunchSpec) -> Result<RuntimeProcess, LaunchError> {
        Err(LaunchError::Unavailable(self.why.clone()))
    }

    fn kernel(&self) -> KernelHealth {
        kernel_health(&probe::probe())
    }

    fn kind(&self) -> LauncherKind {
        LauncherKind::Sandbox
    }
}

/// The production launcher for `paths`: a [`SandboxLauncher`] when the exec and runtime module
/// are installed, else a [`RefusingLauncher`] naming what is missing.
pub fn production_launcher(paths: &Paths) -> Arc<dyn RuntimeLauncher> {
    let files = SandboxFiles::from_paths(paths);
    for (what, p) in [("bathys-sandbox", &files.exec), ("runtime.wasm", &files.runtime_wasm)] {
        if !p.is_file() {
            return Arc::new(RefusingLauncher::new(format!("{what} is not installed at {}", p.display())));
        }
    }
    match SandboxLauncher::new(files) {
        Ok(l) => Arc::new(l),
        Err(e) => Arc::new(RefusingLauncher::new(format!("cannot start the spawner thread: {e}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_launcher_refuses_real_paths() {
        let real = Paths { isolated: false, ..Paths::under(Path::new("/nonexistent")) };
        assert!(matches!(NativeLauncher::new("/bin/true", &real), Err(LaunchError::Unavailable(_))));
    }

    #[tokio::test]
    async fn refusing_launcher_fails_closed() {
        let l = RefusingLauncher::new("no exec");
        let spec = LaunchSpec::new(PluginId::new("io.example.l.x").unwrap(), PathBuf::from("/x"));
        assert_eq!(l.launch(&spec).await.unwrap_err(), LaunchError::Unavailable("no exec".into()));
    }

    #[tokio::test]
    async fn production_launcher_without_install_refuses() {
        let d = tempfile::tempdir().unwrap();
        let l = production_launcher(&Paths::under(d.path()));
        let spec = LaunchSpec::new(PluginId::new("io.example.l.x").unwrap(), d.path().to_owned());
        assert!(matches!(l.launch(&spec).await, Err(LaunchError::Unavailable(m)) if m.contains("bathys-sandbox")));
    }

    #[tokio::test]
    async fn native_launcher_starts_and_kills() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::under(d.path());
        // Any program works for the plumbing: `cat` echoes stdin.
        let Some(cat) = probe::find_in_path("cat") else { return };
        let l = NativeLauncher::new(cat, &paths).unwrap();
        let spec = LaunchSpec::new(PluginId::new("io.example.l.x").unwrap(), d.path().to_owned());
        // `cat --plugin-dir <dir>` fails immediately (unknown option): exit is classified.
        let mut p = l.launch(&spec).await.unwrap();
        let status = tokio::task::spawn_blocking(move || p.child.wait()).await.unwrap().unwrap();
        assert!(!status.success());
    }
}
