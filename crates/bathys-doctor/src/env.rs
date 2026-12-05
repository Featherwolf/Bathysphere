// SPDX-License-Identifier: GPL-2.0-or-later
//! The system the probes look at.
//!
//! [`Env`] is kit v0's `BATHYS_PROBE_ROOT` in Rust: every logical path (`/sys/...`, `/proc/...`,
//! `$HOME/...`) resolves below [`Env::root`], which is `/` on a device and a fixture tree in tests.
//! External programs (`systemctl`, `bwrap`, `unshare`, `df` …) run through a [`Runner`], so tests
//! answer them with scripted output and can check which commands ran. The probes only ever run
//! read-only commands; [`READ_ONLY_COMMANDS`] lists every program and verb they may use, and
//! [`SystemRunner`] refuses anything else (fail closed).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Programs the probes may run, with the first argument they may run them with (`*`: any).
/// Everything else is refused by [`SystemRunner`].
pub const READ_ONLY_COMMANDS: &[(&str, &str)] = &[
    ("systemctl", "--user"),
    ("systemctl", "--system"),
    ("unshare", "-Ur"),
    ("bwrap", "--version"),
    ("bwrap", "--unshare-user"),
    ("bwrap", "--unshare-all"),
    ("rpm", "-q"),
    ("dpkg-query", "-W"),
    ("journalctl", "--user"),
    ("journalctl", "--system"),
];

/// A finished command.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Output {
    /// Exit code (`None` when killed by a signal or the time limit).
    pub code: Option<i32>,
    /// Standard output (lossy UTF-8, at most 4 MiB).
    pub stdout: String,
    /// Standard error (lossy UTF-8, at most 64 KiB).
    pub stderr: String,
    /// It ran into the time limit and was killed.
    pub timed_out: bool,
}

impl Output {
    /// Exit code 0.
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }
}

/// Runs external programs for the probes.
pub trait Runner: Send + Sync {
    /// Is `program` available?
    fn have(&self, program: &str) -> bool;
    /// Run `argv` (program first) with a time limit. `None` when the program is missing or the
    /// command is not allowed.
    fn run(&self, argv: &[&str], timeout: Duration) -> Option<Output>;
    /// Every command line run so far (program and arguments), for the doctor log and tests.
    fn calls(&self) -> Vec<Vec<String>>;
}

/// Is this command line one of [`READ_ONLY_COMMANDS`]?
pub fn allowed(argv: &[&str]) -> bool {
    let Some(prog) = argv.first() else { return false };
    let first = argv.get(1).copied().unwrap_or("");
    let name = Path::new(prog).file_name().and_then(|n| n.to_str()).unwrap_or("");
    READ_ONLY_COMMANDS.iter().any(|(p, a)| *p == name && (*a == "*" || *a == first))
}

/// The real runner: a clean environment (`LC_ALL=C`, no pager, no colours, only the session
/// variables the commands need), stdin from `/dev/null`, bounded output, a hard time limit.
#[derive(Debug)]
pub struct SystemRunner {
    path: Vec<PathBuf>,
    env: Vec<(String, String)>,
    calls: Mutex<Vec<Vec<String>>>,
}

impl SystemRunner {
    /// A runner that searches `path_var` (a `PATH` value) and passes these session variables
    /// (`HOME`, `XDG_RUNTIME_DIR`, `DBUS_SESSION_BUS_ADDRESS`, when set) to every command.
    pub fn new(path_var: &str, session: &[(&str, Option<String>)]) -> SystemRunner {
        let path = path_var.split(':').filter(|p| p.starts_with('/')).map(PathBuf::from).collect();
        let mut env: Vec<(String, String)> = [
            ("LC_ALL", "C"),
            ("SYSTEMD_PAGER", "cat"),
            ("SYSTEMD_COLORS", "0"),
            ("PAGER", "cat"),
            ("NO_COLOR", "1"),
            ("COLUMNS", "4000"),
            ("PATH", path_var),
        ]
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
        for (k, v) in session {
            if let Some(v) = v {
                env.push(((*k).to_owned(), v.clone()));
            }
        }
        SystemRunner { path, env, calls: Mutex::new(Vec::new()) }
    }

    /// From the process environment.
    pub fn from_process() -> SystemRunner {
        let path = std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".into());
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        SystemRunner::new(
            &path,
            &[
                ("HOME", var("HOME")),
                ("XDG_RUNTIME_DIR", var("XDG_RUNTIME_DIR")),
                ("DBUS_SESSION_BUS_ADDRESS", var("DBUS_SESSION_BUS_ADDRESS")),
            ],
        )
    }

    fn find(&self, program: &str) -> Option<PathBuf> {
        if program.contains('/') {
            let p = PathBuf::from(program);
            return is_executable(&p).then_some(p);
        }
        self.path.iter().map(|d| d.join(program)).find(|p| is_executable(p))
    }
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn read_capped(mut r: impl Read, cap: usize) -> String {
    let mut buf = Vec::new();
    let _ = (&mut r).take(cap as u64).read_to_end(&mut buf);
    // Drain the rest so the child never blocks on a full pipe.
    let _ = std::io::copy(&mut r, &mut std::io::sink());
    String::from_utf8_lossy(&buf).into_owned()
}

impl Runner for SystemRunner {
    fn have(&self, program: &str) -> bool {
        self.find(program).is_some()
    }

    fn run(&self, argv: &[&str], timeout: Duration) -> Option<Output> {
        if !allowed(argv) {
            return None;
        }
        let exe = self.find(argv[0])?;
        self.calls.lock().unwrap_or_else(|p| p.into_inner()).push(argv.iter().map(|s| (*s).to_owned()).collect());
        let mut cmd = Command::new(exe);
        cmd.args(&argv[1..]).env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        {
            use std::os::unix::process::CommandExt;
            // Own process group, so a timeout kills helpers the command started too.
            cmd.process_group(0);
        }
        let mut child = cmd.spawn().ok()?;
        let out = child.stdout.take()?;
        let err = child.stderr.take()?;
        let t_out = std::thread::spawn(move || read_capped(out, 4 << 20));
        let t_err = std::thread::spawn(move || read_capped(err, 64 << 10));
        let start = Instant::now();
        let mut timed_out = false;
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) if start.elapsed() >= timeout => {
                    timed_out = true;
                    // SAFETY: kill(2) on the child's own process group.
                    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
                    let _ = child.kill();
                    break child.wait().ok();
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(_) => break None,
            }
        };
        let stdout = t_out.join().unwrap_or_default();
        let stderr = t_err.join().unwrap_or_default();
        Some(Output { code: if timed_out { None } else { status.and_then(|s| s.code()) }, stdout, stderr, timed_out })
    }

    fn calls(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

/// One scripted answer of a [`ScriptedRunner`].
#[derive(Debug, Clone)]
pub struct Rule {
    /// The command line, joined with spaces, must start with this.
    pub prefix: String,
    /// Output.
    pub out: Output,
}

/// A runner for tests: answers command lines from rules (first matching prefix wins) and
/// records every call, including refused ones.
#[derive(Debug, Default)]
pub struct ScriptedRunner {
    programs: Vec<String>,
    rules: Vec<Rule>,
    calls: Mutex<Vec<Vec<String>>>,
}

impl ScriptedRunner {
    /// No programs.
    pub fn new() -> ScriptedRunner {
        ScriptedRunner::default()
    }

    /// Answer command lines starting with `prefix` (the program counts as present).
    pub fn rule(mut self, prefix: &str, code: i32, stdout: &str) -> ScriptedRunner {
        let prog = prefix.split(' ').next().unwrap_or_default().to_owned();
        if !self.programs.contains(&prog) {
            self.programs.push(prog);
        }
        self.rules.push(Rule {
            prefix: prefix.to_owned(),
            out: Output { code: Some(code), stdout: stdout.to_owned(), ..Default::default() },
        });
        self
    }

    /// Answer with a time-out.
    pub fn hang(mut self, prefix: &str) -> ScriptedRunner {
        let prog = prefix.split(' ').next().unwrap_or_default().to_owned();
        if !self.programs.contains(&prog) {
            self.programs.push(prog);
        }
        self.rules.push(Rule {
            prefix: prefix.to_owned(),
            out: Output { code: None, timed_out: true, ..Default::default() },
        });
        self
    }

    /// Mark a program present without rules (calls get exit 1).
    pub fn program(mut self, prog: &str) -> ScriptedRunner {
        self.programs.push(prog.to_owned());
        self
    }
}

impl Runner for ScriptedRunner {
    fn have(&self, program: &str) -> bool {
        self.programs.iter().any(|p| p == program)
    }

    fn run(&self, argv: &[&str], _timeout: Duration) -> Option<Output> {
        self.calls.lock().unwrap_or_else(|p| p.into_inner()).push(argv.iter().map(|s| (*s).to_owned()).collect());
        if !allowed(argv) || !self.have(argv[0]) {
            return None;
        }
        let line = argv.join(" ");
        Some(
            self.rules
                .iter()
                .find(|r| line.starts_with(&r.prefix))
                .map(|r| r.out.clone())
                .unwrap_or(Output { code: Some(1), ..Default::default() }),
        )
    }

    fn calls(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

/// What `landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION)` answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LandlockAnswer {
    /// The ABI version.
    Abi(u32),
    /// An errno (38 ENOSYS: not built in; 95 EOPNOTSUPP: switched off at boot).
    Errno(i32),
    /// Not asked.
    Unknown,
}

/// Ask the running kernel (syscall 444 on x86_64 and aarch64; one harmless call).
pub fn landlock_abi_now() -> LandlockAnswer {
    // SAFETY: landlock_create_ruleset with a NULL attr, size 0 and the VERSION flag only returns
    // the ABI version (or an errno); it creates nothing.
    let r = unsafe { libc::syscall(444, std::ptr::null::<u8>(), 0usize, 1u32) };
    if r >= 0 {
        LandlockAnswer::Abi(r as u32)
    } else {
        LandlockAnswer::Errno(std::io::Error::last_os_error().raw_os_error().unwrap_or(0))
    }
}

/// The system view of one doctor run.
#[derive(Clone)]
pub struct Env {
    /// Where logical `/` is (`/` on a device).
    pub root: PathBuf,
    /// The user's home (logical, absolute).
    pub home: PathBuf,
    /// The user name (only for redaction and `hhd@<user>` matching; never written).
    pub user: String,
    /// The uid.
    pub uid: u32,
    /// `XDG_RUNTIME_DIR` (logical).
    pub runtime_dir: Option<PathBuf>,
    /// Session variables the probes read: `DISPLAY`, `SSH_CONNECTION`, `SSH_TTY`,
    /// `XDG_CURRENT_DESKTOP`, `XDG_SESSION_TYPE`, `DESKTOP_SESSION`, `XDG_STATE_HOME`,
    /// `XDG_CONFIG_HOME`. Nothing else of the environment is looked at.
    pub vars: BTreeMap<String, String>,
    /// External programs.
    pub runner: Arc<dyn Runner>,
    /// The Landlock answer (asked once when the env is built).
    pub landlock: LandlockAnswer,
    /// Clock ticks per second (for `/proc/<pid>/stat` start times).
    pub clk_tck: u64,
}

/// Session variables [`Env::from_process`] copies.
pub const SESSION_VARS: [&str; 8] = [
    "DISPLAY",
    "SSH_CONNECTION",
    "SSH_TTY",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_TYPE",
    "DESKTOP_SESSION",
    "XDG_STATE_HOME",
    "XDG_CONFIG_HOME",
];

impl Env {
    /// The running system.
    pub fn from_process() -> Option<Env> {
        let home = std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute() && p != Path::new("/"))?;
        let uid = unsafe { libc::getuid() };
        let user = std::env::var("USER")
            .ok()
            .or_else(|| std::env::var("LOGNAME").ok())
            .filter(|u| !u.is_empty())
            .or_else(|| user_name_from_passwd(Path::new("/etc/passwd"), uid))
            .unwrap_or_default();
        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute());
        let mut vars = BTreeMap::new();
        for k in SESSION_VARS {
            if let Ok(v) = std::env::var(k) {
                vars.insert(k.to_owned(), v);
            }
        }
        // SAFETY: sysconf has no preconditions.
        let tck = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        Some(Env {
            root: PathBuf::from("/"),
            home: PathBuf::from(home.to_string_lossy().trim_end_matches('/')),
            user,
            uid,
            runtime_dir,
            vars,
            runner: Arc::new(SystemRunner::from_process()),
            landlock: landlock_abi_now(),
            clk_tck: if tck > 0 { tck as u64 } else { 100 },
        })
    }

    /// A fixture system below `root`.
    pub fn fake(root: impl Into<PathBuf>, home: &str, user: &str, uid: u32, runner: Arc<dyn Runner>) -> Env {
        Env {
            root: root.into(),
            home: PathBuf::from(home),
            user: user.to_owned(),
            uid,
            runtime_dir: Some(PathBuf::from(format!("/run/user/{uid}"))),
            vars: BTreeMap::new(),
            runner,
            landlock: LandlockAnswer::Unknown,
            clk_tck: 100,
        }
    }

    /// Is this the real system (root `/`)?
    pub fn is_real(&self) -> bool {
        self.root == Path::new("/")
    }

    /// The real location of a logical absolute path.
    pub fn p(&self, logical: impl AsRef<Path>) -> PathBuf {
        let l = logical.as_ref();
        if self.is_real() {
            return l.to_path_buf();
        }
        let rel = l.strip_prefix("/").unwrap_or(l);
        self.root.join(rel)
    }

    /// The real location of `$HOME/<rel>`.
    pub fn h(&self, rel: &str) -> PathBuf {
        self.p(self.home.join(rel))
    }

    /// The logical path for a real one (the fixture prefix removed).
    pub fn logical(&self, real: &Path) -> PathBuf {
        if self.is_real() {
            return real.to_path_buf();
        }
        match real.strip_prefix(&self.root) {
            Ok(rel) => Path::new("/").join(rel),
            Err(_) => real.to_path_buf(),
        }
    }

    /// A logical path with the home folder written as `~`.
    pub fn tilde(&self, logical: &Path) -> String {
        let s = logical.to_string_lossy().into_owned();
        let mut homes = vec![self.home.to_string_lossy().into_owned()];
        if !self.user.is_empty() {
            homes.push(format!("/var/home/{}", self.user));
            homes.push(format!("/home/{}", self.user));
        }
        for h in homes {
            if h.is_empty() || h == "/" {
                continue;
            }
            if s == h {
                return "~".into();
            }
            if let Some(rest) = s.strip_prefix(&format!("{h}/")) {
                return format!("~/{rest}");
            }
        }
        s
    }

    /// A session variable.
    pub fn var(&self, k: &str) -> Option<&str> {
        self.vars.get(k).map(String::as_str).filter(|v| !v.is_empty())
    }

    /// `$XDG_STATE_HOME` (logical), default `~/.local/state`.
    pub fn state_home(&self) -> PathBuf {
        self.var("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| self.home.join(".local/state"))
    }

    /// `$XDG_CONFIG_HOME` (logical), default `~/.config`.
    pub fn config_home(&self) -> PathBuf {
        self.var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| self.home.join(".config"))
    }
}

/// The name of `uid` in a passwd file (fallback when `USER` is unset).
pub fn user_name_from_passwd(passwd: &Path, uid: u32) -> Option<String> {
    let text = crate::fsx::read_small(passwd, 4 << 20)?;
    text.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() > 2 && f[2] == uid.to_string()).then(|| f[0].to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist() {
        assert!(allowed(&["systemctl", "--user", "show"]));
        assert!(allowed(&["/usr/bin/bwrap", "--version"]));
        assert!(!allowed(&["systemctl", "restart", "steam"]));
        assert!(!allowed(&["sudo", "-n", "true"]));
        assert!(!allowed(&["busctl", "--user", "call"]));
        assert!(!allowed(&[]));
    }

    #[test]
    fn system_runner_times_out_and_refuses() {
        let r = SystemRunner::new("/usr/bin:/bin", &[]);
        assert!(r.run(&["sh", "-c", "sleep 5"], Duration::from_millis(50)).is_none(), "sh is not allowed");
        assert!(r.calls().is_empty());
        if r.have("systemctl") {
            let o = r.run(&["systemctl", "--user", "--version"], Duration::from_secs(5)).unwrap();
            assert!(!o.timed_out);
        }
    }

    #[test]
    fn paths_and_tilde() {
        let env = Env::fake("/tmp/fx", "/home/deck", "deck", 1000, Arc::new(ScriptedRunner::new()));
        assert_eq!(env.p("/sys/class/dmi/id"), PathBuf::from("/tmp/fx/sys/class/dmi/id"));
        assert_eq!(env.h(".steam/steam"), PathBuf::from("/tmp/fx/home/deck/.steam/steam"));
        assert_eq!(env.logical(Path::new("/tmp/fx/home/deck/x")), PathBuf::from("/home/deck/x"));
        assert_eq!(env.tilde(Path::new("/home/deck/.local/share/Steam")), "~/.local/share/Steam");
        assert_eq!(env.tilde(Path::new("/var/home/deck")), "~");
        assert_eq!(env.tilde(Path::new("/home/deckard/x")), "/home/deckard/x");
        assert_eq!(env.state_home(), PathBuf::from("/home/deck/.local/state"));
    }
}
