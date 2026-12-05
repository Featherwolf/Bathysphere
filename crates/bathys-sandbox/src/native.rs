// SPDX-License-Identifier: GPL-2.0-or-later
//! Python backends (SPEC §5.1 native mode, §5.5): [`spawn_backend`] starts a package's backend in
//! a native sandbox, bwrap around `bathys-sandbox --native`, which isolates itself and executes the
//! interpreter on the bridge with an empty environment.
//!
//! A launch needs bwrap, Landlock and a scope (`systemd-run --user --scope` with
//! [`CgroupLimits::backend`]); without one of them it fails closed with health's words
//! ([`NEED_BWRAP`], [`NEED_LANDLOCK`], [`NO_CGROUP`]). Inside, the backend sees Decky's layout:
//! - read-only: the exec and the bridge (`/app`), with `files.plugin` the plugin's `files/` at
//!   `/app/files`, the interpreter, its stdlib and the library
//!   closure of both and of each declared program, each program, the package at
//!   `~/homebrew/plugins/<name>`, a made-up `/etc` (`passwd` and `group` from descriptors,
//!   `localtime`, `ld.so.cache`), the declared `homeRead` and `systemRead` files from descriptors
//!   opened here, and `/dev/null` over `/proc/sys/kernel/random/boot_id`;
//! - read-write: `~/homebrew/settings`, `data` and `logs` `/<name>` and a `/tmp` tmpfs;
//! - the user's own uid and gid (bwrap's default).
//!
//! The exec's Landlock grants reading exactly those binds, `/dev` and `/proc/self`, writing the
//! writable ones and `/dev/null`, and executing the interpreter, `ld.so` and the declared
//! programs. A program's closure comes from the interpreter's loader `--list` run in a sandbox of
//! the same kind with no user data; nothing a package names is executed outside one.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::{CStr, CString, OsStr, OsString};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use crate::launch::{
    attempt, bwrap_has, payload_pipe, unit_name, Attempt, CgroupLimits, SandboxChild, SandboxProcess, SpawnError,
    SpawnOptions, APP_EXEC, BWRAP_NAMESPACE_ARGS,
};
use crate::probe::{self, HostProbe};
use crate::report::IsolationReport;
use crate::selftest::{SelftestOutcome, SelftestParams};

/// Health and Home when bwrap is missing (§5.1).
pub const NEED_BWRAP: &str = "Python backends need bubblewrap";
/// Health and Home when Landlock is missing.
pub const NEED_LANDLOCK: &str = "Python backends need Landlock";
/// Health and Home when the user manager refuses scopes.
pub const NO_CGROUP: &str = "no cgroup limits: Python backends off";
/// `MemoryMax` of a backend's scope, its `/tmp` included.
pub const BACKEND_MEMORY_MAX_MB: u32 = 512;
/// `TasksMax` of a backend's scope.
pub const BACKEND_TASKS_MAX: u32 = 64;
/// The size of a backend's `/tmp` (bwrap's `--size`, where bwrap has it).
pub const TMP_BYTES: u64 = 128 << 20;
/// The three Decky folders' quota in bytes (§5.5 Files).
pub const QUOTA_BYTES: u64 = 50 << 20;
/// The three Decky folders' quota in entries.
pub const QUOTA_ENTRIES: u64 = 16_384;
/// The system library dirs: a program's closure binds only paths below them (or in the package).
pub const SYSTEM_LIB_DIRS: [&str; 4] = ["/lib", "/lib64", "/usr/lib", "/usr/lib64"];
/// The bridge and the stand-ins inside the sandbox.
pub const APP_DECKY: &str = "/app/decky";
/// The interpreter's flags before the bridge (§5.5 Bridge).
pub const PYTHON_FLAGS: [&str; 5] = ["-I", "-S", "-B", "-X", "utf8"];
/// Host files a native sandbox sees at the same place when they exist.
const ETC_FROM_HOST: [&str; 2] = ["/etc/localtime", "/etc/ld.so.cache"];
/// Hidden behind `/dev/null`.
const BOOT_ID: &str = "/proc/sys/kernel/random/boot_id";
/// How long a program's closure listing may take.
const LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// A backend to start (§5.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendSpec {
    /// The bathys-sandbox binary -> `/app/bathys-sandbox`.
    pub exec: PathBuf,
    /// The interpreter (bathys-proto `Paths::python`) -> its own path, with its stdlib
    /// (`<prefix>/lib/python3.N`) and library closure.
    pub python: PathBuf,
    /// The bridge and the stand-ins (`share/bathysphere/decky`) -> `/app/decky`.
    pub bridge: PathBuf,
    /// The extracted, read-only package -> `~/homebrew/plugins/<name>`.
    pub package: PathBuf,
    /// `<name>`: `plugin.json`'s `name`, else the manifest's; one path segment.
    pub name: String,
    /// `data/plugin-data/<id>/decky`, whose `settings`, `runtime` and `logs` (made when missing)
    /// are the backend's three read-write folders.
    pub decky_dir: PathBuf,
    /// With `files.plugin`, the plugin's `files/` (made when missing) -> `/app/files`, read-only.
    pub files: Option<PathBuf>,
    /// The user's name: `/home/<user>` is `HOME` inside.
    pub user: String,
    /// The user's home, which `home_read` paths are relative to.
    pub home: PathBuf,
    /// The manifest's `programs`.
    pub programs: Vec<String>,
    /// The manifest's `homeRead`.
    pub home_read: Vec<String>,
    /// The manifest's `systemRead`.
    pub system_read: Vec<String>,
}

impl BackendSpec {
    /// `/home/<user>`: `HOME` and `DECKY_USER_HOME` inside.
    pub fn home_inside(&self) -> PathBuf {
        Path::new("/home").join(&self.user)
    }

    fn homebrew(&self) -> PathBuf {
        self.home_inside().join("homebrew")
    }

    /// `~/homebrew/plugins/<name>`, the package inside (`DECKY_PLUGIN_DIR`).
    pub fn plugin_dir_inside(&self) -> PathBuf {
        self.homebrew().join("plugins").join(&self.name)
    }

    /// The settings, runtime and logs folders: (on the host, inside).
    pub fn decky_dirs(&self) -> [(PathBuf, PathBuf); 3] {
        [("settings", "settings"), ("runtime", "data"), ("logs", "logs")]
            .map(|(host, inside)| (self.decky_dir.join(host), self.homebrew().join(inside).join(&self.name)))
    }

    /// `init`'s `env` (§5.5 Lifecycle): `version` is the manifest's, `author` its `authors` joined
    /// with `, `.
    pub fn env(&self, version: &str, author: &str) -> BTreeMap<String, String> {
        let s = |p: PathBuf| p.display().to_string();
        let [settings, runtime, logs] = self.decky_dirs().map(|(_, inside)| s(inside));
        let home = s(self.home_inside());
        [
            ("HOME", home.clone()),
            ("USER", self.user.clone()),
            ("DECKY_USER", self.user.clone()),
            ("DECKY_USER_HOME", home),
            ("DECKY_HOME", s(self.homebrew())),
            ("DECKY_PLUGIN_DIR", s(self.plugin_dir_inside())),
            ("DECKY_PLUGIN_NAME", self.name.clone()),
            ("DECKY_PLUGIN_VERSION", version.to_owned()),
            ("DECKY_PLUGIN_AUTHOR", author.to_owned()),
            ("DECKY_PLUGIN_LOG", format!("{logs}/plugin.log")),
            ("DECKY_PLUGIN_SETTINGS_DIR", settings),
            ("DECKY_PLUGIN_RUNTIME_DIR", runtime),
            ("DECKY_PLUGIN_LOG_DIR", logs),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect()
    }
}

/// One path segment (§5.5 Files): not empty, `.` or `..`, no `/` or control character, at most
/// 255 bytes.
pub fn is_segment(s: &str) -> bool {
    !s.is_empty() && s.len() <= 255 && s != "." && s != ".." && !s.contains('/') && !s.chars().any(char::is_control)
}

/// Only plain components, after a `/` when `absolute`.
fn plain(p: &str, absolute: bool) -> bool {
    let p = Path::new(p);
    p.is_absolute() == absolute && p.components().all(|c| matches!(c, Component::Normal(_) | Component::RootDir))
}

fn validate(s: &BackendSpec) -> Result<(), SpawnError> {
    let bad = |m: String| Err(SpawnError::InvalidSpec(m));
    if !is_segment(&s.name) {
        // Not quoted: plugin.json's name is the plugin's text, and health shows this (§5.1).
        return bad("the backend's name (plugin.json's, else the manifest's) is not one path segment".into());
    }
    if !is_segment(&s.user) || s.user.contains(':') {
        return bad(format!("the user name {:?} cannot be used in /etc/passwd", s.user));
    }
    for (what, p) in [("exec", &s.exec), ("python", &s.python), ("bridge", &s.bridge), ("package", &s.package)] {
        if !p.is_absolute() || !p.exists() {
            return bad(format!("{what} is not an absolute path that exists: {}", p.display()));
        }
    }
    if !s.decky_dir.is_absolute() || !s.home.is_absolute() {
        return bad("decky_dir and home must be absolute".into());
    }
    for p in &s.programs {
        if !(p.starts_with("/usr/bin/") && plain(p, true) || p.starts_with("bin/") && plain(p, false)) {
            return bad(format!("program {p:?} is neither /usr/bin/… nor bin/…"));
        }
    }
    match s.home_read.iter().find(|p| !plain(p, false)).or(s.system_read.iter().find(|p| !plain(p, true))) {
        Some(p) => bad(format!("declared read {p:?} is not a plain path")),
        None => Ok(()),
    }
}

/// Health's words when this device cannot run backends at all (bwrap first, then Landlock);
/// `bwrap` is [`probe::check_bwrap`]'s result. A refused scope shows at launch ([`NO_CGROUP`]).
pub fn unavailable(probe: &HostProbe, bwrap: &Result<(), String>) -> Option<&'static str> {
    if bwrap.is_err() {
        Some(NEED_BWRAP)
    } else if probe.landlock_abi.is_none() {
        Some(NEED_LANDLOCK)
    } else {
        None
    }
}

/// The native rules an older Landlock ABI lacks, named for health (§5.1).
pub fn landlock_gaps(abi: u32) -> Option<String> {
    let missing: Vec<&str> = [
        (3, "truncation outside the writable folders (ABI 3)"),
        (4, "TCP bind and connect (ABI 4)"),
        (6, "abstract unix sockets and signals outside the sandbox (ABI 6)"),
    ]
    .into_iter()
    .filter(|(n, _)| abi < *n)
    .map(|(_, s)| s)
    .collect();
    (!missing.is_empty()).then(|| format!("Landlock ABI {abi} lacks rules for {}", missing.join(", ")))
}

/// Everything a native sandbox binds and allows, decided before its command line is built. Paths
/// are inside the sandbox unless they are a bind's source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    /// The bwrap binary.
    pub bwrap: PathBuf,
    /// bwrap has `--disable-userns`.
    pub disable_userns: bool,
    /// `--size` of `/tmp`, where bwrap has it.
    pub tmp_size: Option<u64>,
    /// `--ro-bind source dest`, in order.
    pub ro: Vec<(PathBuf, PathBuf)>,
    /// `--bind source dest`.
    pub rw: Vec<(PathBuf, PathBuf)>,
    /// `--ro-bind-data fd dest`: the made-up `/etc/passwd` and `/etc/group`.
    pub data: Vec<(RawFd, PathBuf)>,
    /// `--ro-bind-fd fd dest`: the declared reads.
    pub fds: Vec<(RawFd, PathBuf)>,
    /// What may be executed.
    pub exec: Vec<PathBuf>,
    /// Further `--read` paths: `/dev` and `/proc/self` for a backend, none for a listing.
    pub reads: Vec<PathBuf>,
    /// Process creation is allowed (the manifest declares programs).
    pub programs: bool,
    /// `RLIMIT_FSIZE`.
    pub fsize: Option<u64>,
    /// What the exec runs.
    pub argv: Vec<OsString>,
}

impl Layout {
    /// Bind `source` read-only at `dest`, unless a bind already covers `dest`.
    fn ro(&mut self, source: &Path, dest: &Path) {
        if !self.ro.iter().any(|(_, d)| dest.starts_with(d)) {
            self.ro.push((source.to_path_buf(), dest.to_path_buf()));
        }
    }
}

/// The command line of a native sandbox (without the scope prefix); `token_fd`: the escape
/// selftest's token.
pub fn command_line(l: &Layout, token_fd: Option<RawFd>) -> Vec<OsString> {
    let mut v: Vec<OsString> = vec![l.bwrap.clone().into()];
    macro_rules! add {
        ($($a:expr),+) => { $( v.push(AsRef::<OsStr>::as_ref(&$a).to_os_string()); )+ };
    }
    for a in BWRAP_NAMESPACE_ARGS {
        add!(a);
    }
    if l.disable_userns {
        add!("--disable-userns");
    }
    for (source, dest) in &l.ro {
        add!("--ro-bind", source, dest);
    }
    for (source, dest) in &l.rw {
        add!("--bind", source, dest);
    }
    for (fd, dest) in &l.data {
        add!("--ro-bind-data", fd.to_string(), dest);
    }
    for f in ETC_FROM_HOST {
        add!("--ro-bind-try", f, f);
    }
    add!("--proc", "/proc", "--ro-bind", "/dev/null", BOOT_ID, "--dev", "/dev");
    if let Some(n) = l.tmp_size {
        add!("--size", n.to_string());
    }
    add!("--tmpfs", "/tmp");
    // After /proc and the made-up /etc: a declared /proc/cmdline or /etc file shows the real one.
    for (fd, dest) in &l.fds {
        add!("--ro-bind-fd", fd.to_string(), dest);
    }
    add!("--chdir", "/", "--", APP_EXEC, "--native");
    if l.programs {
        add!("--programs");
    }
    if let Some(n) = l.fsize {
        add!("--fsize", n.to_string());
    }
    let binds = l.ro.iter().map(|(_, d)| d).chain(l.data.iter().map(|(_, d)| d)).chain(l.fds.iter().map(|(_, d)| d));
    for r in
        binds.map(|d| d.as_os_str()).chain(ETC_FROM_HOST.map(OsStr::new)).chain(l.reads.iter().map(|r| r.as_os_str()))
    {
        add!("--read", r);
    }
    for w in l.rw.iter().map(|(_, d)| d.as_os_str()).chain(["/tmp", "/dev/null"].map(OsStr::new)) {
        add!("--write", w);
    }
    for x in &l.exec {
        add!("--exec", x);
    }
    if let Some(fd) = token_fd {
        add!("--selftest", "escape", "--token-fd", fd.to_string());
    }
    add!("--");
    v.extend(l.argv.iter().cloned());
    v
}

/// The interpreter: its canonical path, its stdlib (`lib/python3.N` and the release's zip
/// `lib/python3N.zip`, §5.5, whichever exist), its loader and the library closure of it and of the
/// stdlib's extension modules.
struct Interpreter {
    path: PathBuf,
    stdlib: Vec<PathBuf>,
    loader: Option<PathBuf>,
    libs: BTreeSet<PathBuf>,
}

fn interpreter(python: &Path) -> Result<Interpreter, String> {
    let path = python.canonicalize().map_err(|e| format!("{}: {e}", python.display()))?;
    let version = path.file_name().and_then(OsStr::to_str).and_then(|n| n.strip_prefix("python3."));
    let (dir, zip) = match (version, path.parent().and_then(Path::parent)) {
        (Some(v), Some(prefix)) if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) => {
            (prefix.join(format!("lib/python3.{v}")), prefix.join(format!("lib/python3{v}.zip")))
        }
        _ => return Err(format!("{} is not a python3.N binary", path.display())),
    };
    if !dir.join("os.py").is_file() && !zip.is_file() {
        return Err(format!("{} has no stdlib at {} or {}", path.display(), dir.display(), zip.display()));
    }
    let loader = crate::elf::file_interpreter(&path)?;
    let mut libs: BTreeSet<PathBuf> = crate::elf::needed_binds(&path)?.into_iter().collect();
    // Extension modules whose libraries cannot all be found would not import anyway.
    if let (Some(loader), Ok(d)) = (&loader, std::fs::read_dir(dir.join("lib-dynload"))) {
        for m in d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "so")) {
            libs.extend(crate::elf::list(loader, &m).unwrap_or_default());
        }
    }
    let stdlib = [dir, zip].into_iter().filter(|p| p.exists()).collect();
    Ok(Interpreter { path, stdlib, loader, libs })
}

/// A declared program: (on the host, inside), when it is there.
fn program(s: &BackendSpec, p: &str) -> Option<(PathBuf, PathBuf)> {
    let (host, inside) = match p.strip_prefix("bin/") {
        Some(_) => (s.package.join(p), s.plugin_dir_inside().join(p)),
        None => (Path::new(p).canonicalize().ok()?, PathBuf::from(p)),
    };
    host.is_file().then_some((host, inside))
}

type ListKey = (PathBuf, Option<SystemTime>, u64);
static LISTED: Mutex<Option<HashMap<ListKey, Option<Vec<PathBuf>>>>> = Mutex::new(None);

/// A program's library closure: none for a static one; for one whose `PT_INTERP` is the
/// interpreter's loader, that loader's `--list` run in a native sandbox with no user data and no
/// `/dev` or `/proc` to read (so a library path naming a pty or a pipe cannot make it wait), keeping
/// only paths below [`SYSTEM_LIB_DIRS`] (package libraries are in the package's bind). `None`: the
/// program cannot run here (another loader, or the listing failed). Kept per path, size and
/// modification time, a failure too: a package does not change.
fn program_libs(
    s: &BackendSpec,
    l: &Layout,
    loader: Option<&Path>,
    (host, inside): (&Path, &Path),
    opts: &SpawnOptions,
) -> Option<Vec<PathBuf>> {
    let meta = std::fs::metadata(host).ok()?;
    let key = (host.to_path_buf(), meta.modified().ok(), meta.len());
    if let Some(v) = LISTED.lock().expect("listed").as_ref().and_then(|m| m.get(&key)) {
        return v.clone();
    }
    let v = (|| match (crate::elf::file_interpreter(host).ok()?, loader) {
        (None, _) => Some(Vec::new()),
        (Some(i), Some(loader)) if i.canonicalize().ok()? == loader.canonicalize().ok()? => {
            // `l` holds the exec and its libraries so far: nothing of the user's.
            let argv = vec![loader.into(), "--list".into(), inside.into()];
            let mut list = Layout { exec: vec![loader.into()], argv, reads: Vec::new(), ..l.clone() };
            for d in SYSTEM_LIB_DIRS.into_iter().map(Path::new).filter(|d| d.exists()) {
                list.ro(d, d);
            }
            match host.starts_with(&s.package) {
                true => list.ro(&s.package, &s.plugin_dir_inside()),
                false => list.ro(host, inside),
            }
            let out = run_listing(&list, opts).ok()?;
            let system = |p: &PathBuf| SYSTEM_LIB_DIRS.iter().any(|d| p.starts_with(d));
            Some(crate::elf::parse_list(&out).ok()?.into_iter().filter(system).collect())
        }
        _ => None,
    })();
    LISTED.lock().expect("listed").get_or_insert_with(HashMap::new).insert(key, v.clone());
    v
}

/// Run a listing sandbox (no scope: it runs for milliseconds, bounded by [`LIST_TIMEOUT`]) and
/// return its stdout.
fn run_listing(l: &Layout, opts: &SpawnOptions) -> Result<String, String> {
    let (child, _) = match attempt(&command_line(l, None), &[], None, opts.start_timeout, false, &[]) {
        Ok(Attempt::Started(c, line)) => (c, line),
        Ok(Attempt::NoStart { status, stderr }) => return Err(format!("{status}: {stderr}")),
        Err(e) => return Err(e.to_string()),
    };
    let mut p = SandboxProcess { child, bwrap: true, status: None };
    let mut stdout = p.child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = (&mut stdout).take(1 << 20).read_to_string(&mut s);
        s
    });
    match p.wait_timeout(LIST_TIMEOUT).map_err(|e| e.to_string())? {
        Some(status) if status.success() => Ok(reader.join().unwrap_or_default()),
        Some(status) => Err(format!("the listing ended with {status}")),
        None => Err(format!("the listing took longer than {LIST_TIMEOUT:?}")),
    }
}

/// The made-up `/etc/passwd` and `/etc/group` (§5.1): the user's line with an empty GECOS field,
/// and their group's line (from the host's `/etc/group`, else named after the user).
fn etc(user: &str, uid: u32, gid: u32) -> [(String, &'static str); 2] {
    let group = std::fs::read_to_string("/etc/group")
        .ok()
        .and_then(|g| {
            g.lines().find_map(|l| {
                let f: Vec<&str> = l.split(':').collect();
                (f.len() >= 3 && f[2] == gid.to_string() && is_segment(f[0])).then(|| f[0].to_owned())
            })
        })
        .unwrap_or_else(|| user.to_owned());
    [
        (format!("{user}:x:{uid}:{gid}::/home/{user}:/bin/sh\n"), "/etc/passwd"),
        (format!("{group}:x:{gid}:\n"), "/etc/group"),
    ]
}

/// A memfd holding `text`, at offset 0 (bwrap's `--ro-bind-data` reads from the offset).
fn memfd(text: &str) -> io::Result<OwnedFd> {
    let name = CString::new("bathys-etc").expect("no NUL");
    // SAFETY: a valid name; the new descriptor is owned from here.
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh descriptor.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    crate::sys::write_all(fd.as_raw_fd(), text.as_bytes())?;
    // SAFETY: lseek on our own descriptor.
    if unsafe { libc::lseek(fd.as_raw_fd(), 0, libc::SEEK_SET) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(fd)
}

/// `openat2(dir, path, flags | O_CLOEXEC)` with `RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS` and
/// `resolve`.
fn openat2(dir: RawFd, path: &Path, flags: libc::c_int, resolve: u64) -> io::Result<OwnedFd> {
    let c = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: open_how is plain old data (non-exhaustive, so zeroed, then filled in).
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (flags | libc::O_CLOEXEC) as u64;
    how.resolve = resolve | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_MAGICLINKS;
    // SAFETY: valid path and open_how of the size given.
    let fd = unsafe {
        libc::syscall(libc::SYS_openat2, dir, c.as_ptr(), &how as *const libc::open_how, std::mem::size_of_val(&how))
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh descriptor.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
}

/// Is `fd` a regular file (that others may read, when `others`)?
fn regular(fd: &OwnedFd, others: bool) -> bool {
    // SAFETY: stat is plain old data; fstat fills it.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: fstat on our own descriptor.
    let ok = unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } == 0;
    ok && st.st_mode & libc::S_IFMT == libc::S_IFREG && (!others || st.st_mode & libc::S_IROTH != 0)
}

/// The declared reads (§5.1): each `homeRead` path opened beneath the home and each `systemRead`
/// path, as the broker opens them (`openat2`, no symlinks); only regular files, and for
/// `systemRead` only ones others may read. Anything else is not bound.
fn declared_reads(s: &BackendSpec) -> Vec<(OwnedFd, PathBuf)> {
    let mut v = Vec::new();
    // The home itself is the host's choice and may be reached through a symlink (/home -> var/home).
    if let Ok(home) = std::fs::File::open(&s.home) {
        for rel in &s.home_read {
            match openat2(home.as_raw_fd(), Path::new(rel), libc::O_PATH, libc::RESOLVE_BENEATH) {
                Ok(fd) if regular(&fd, false) => v.push((fd, s.home_inside().join(rel))),
                _ => {}
            }
        }
    }
    for p in &s.system_read {
        match openat2(libc::AT_FDCWD, Path::new(p), libc::O_PATH, 0) {
            Ok(fd) if regular(&fd, true) => v.push((fd, PathBuf::from(p))),
            _ => {}
        }
    }
    v
}

/// The bytes in regular files and the number of entries below `dirs` (§5.5 Files), read with
/// `lstat`: each directory is opened beneath its root with `openat2` (no symlink anywhere is
/// followed), one at a time. Counting stops once the entries are over [`QUOTA_ENTRIES`]. An entry
/// that goes while it counts (the backend writes meanwhile) is not skipped, since a folder renamed
/// away would take what it holds out of the count: the count starts over, 10 counts at most.
pub fn decky_usage(dirs: &[PathBuf]) -> io::Result<(u64, u64)> {
    (1..10).fold(count(dirs), |r, _| match r {
        Err(e) if e.kind() == io::ErrorKind::NotFound => count(dirs),
        r => r,
    })
}

fn count(dirs: &[PathBuf]) -> io::Result<(u64, u64)> {
    let (mut bytes, mut entries) = (0u64, 0u64);
    for root in dirs {
        let root = std::fs::File::open(root)?;
        let mut todo = vec![PathBuf::from(".")];
        while let Some(rel) = todo.pop() {
            if entries > QUOTA_ENTRIES {
                return Ok((bytes, entries));
            }
            let dir = openat2(root.as_raw_fd(), &rel, libc::O_RDONLY | libc::O_DIRECTORY, libc::RESOLVE_BENEATH)?;
            // SAFETY: fdopendir takes the descriptor; closedir below releases both.
            let d = unsafe { libc::fdopendir(dir.into_raw_fd()) };
            if d.is_null() {
                return Err(io::Error::last_os_error());
            }
            let r = (|| loop {
                // SAFETY: readdir on an open DIR; the entry is valid until the next call.
                let e = unsafe { libc::readdir(d) };
                if e.is_null() {
                    return Ok(());
                }
                // SAFETY: d_name is NUL-terminated.
                let name = unsafe { CStr::from_ptr((*e).d_name.as_ptr()) };
                if name.to_bytes() == b"." || name.to_bytes() == b".." {
                    continue;
                }
                // SAFETY: stat is plain old data; fstatat on the open directory fills it.
                let mut st: libc::stat = unsafe { std::mem::zeroed() };
                if unsafe { libc::fstatat(libc::dirfd(d), name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
                    return Err(io::Error::last_os_error());
                }
                entries += 1;
                match st.st_mode & libc::S_IFMT {
                    libc::S_IFREG => bytes += st.st_size as u64,
                    libc::S_IFDIR => todo.push(rel.join(OsStr::from_bytes(name.to_bytes()))),
                    _ => {}
                }
            })();
            // SAFETY: d came from fdopendir.
            unsafe { libc::closedir(d) };
            r?;
        }
    }
    Ok((bytes, entries))
}

/// Decide the binds of `s`'s backend; returns the layout and the descriptors it names.
fn plan(s: &BackendSpec, opts: &SpawnOptions, bwrap: &Path) -> Result<(Layout, Vec<OwnedFd>), SpawnError> {
    let py = interpreter(&s.python).map_err(SpawnError::InvalidSpec)?;
    // SAFETY: getuid and getgid cannot fail.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let mut l = Layout {
        bwrap: bwrap.to_path_buf(),
        disable_userns: bwrap_has(bwrap, "--disable-userns"),
        tmp_size: bwrap_has(bwrap, "--size").then_some(TMP_BYTES),
        reads: vec!["/dev".into(), "/proc/self".into()],
        ..Layout::default()
    };
    l.ro(&s.exec, Path::new(APP_EXEC));
    for lib in crate::elf::needed_binds(&s.exec).map_err(SpawnError::InvalidSpec)? {
        l.ro(&lib, &lib);
    }
    l.exec = py.loader.iter().cloned().collect();
    // The listing sandboxes start from here: the exec and its libraries, nothing of the user's.
    for (host, inside) in s.programs.iter().filter_map(|p| program(s, p)) {
        let Some(libs) = program_libs(s, &l, py.loader.as_deref(), (&host, &inside), opts) else { continue };
        for lib in libs {
            l.ro(&lib, &lib);
        }
        if !host.starts_with(&s.package) {
            l.ro(&host, &inside);
        }
        l.exec.push(inside);
    }
    l.ro(&s.bridge, Path::new(APP_DECKY));
    if let Some(files) = &s.files {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(files)?;
        l.ro(files, Path::new("/app/files"));
    }
    for lib in &py.libs {
        l.ro(lib, lib);
    }
    l.ro(&py.path, &py.path);
    for s in &py.stdlib {
        l.ro(s, s);
    }
    l.exec.push(py.path.clone());
    l.ro(&s.package, &s.plugin_dir_inside());
    for (host, inside) in s.decky_dirs() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&host)?;
        l.rw.push((host, inside));
    }
    let mut fds = Vec::new();
    for (text, dest) in etc(&s.user, uid, gid) {
        let fd = memfd(&text)?;
        l.data.push((fd.as_raw_fd(), dest.into()));
        fds.push(fd);
    }
    for (fd, dest) in declared_reads(s) {
        l.fds.push((fd.as_raw_fd(), dest));
        fds.push(fd);
    }
    l.programs = !s.programs.is_empty();
    l.argv = std::iter::once(py.path.into_os_string())
        .chain(PYTHON_FLAGS.map(OsString::from))
        .chain([OsString::from(format!("{APP_DECKY}/bridge.py"))])
        .collect();
    Ok((l, fds))
}

/// Start `s`'s backend (§5.1 native mode). Returns once the exec announced its isolation, which
/// must be bwrap, Landlock and seccomp; stdin and stdout carry the §5.5 lines. Spawn from a
/// long-lived thread (bwrap's `--die-with-parent`).
pub fn spawn_backend(s: &BackendSpec, opts: &SpawnOptions) -> Result<SandboxChild, SpawnError> {
    launch(s, opts, None)
}

/// `--selftest escape --native` in a sandbox launched exactly like `s`'s backend.
pub fn run_backend_selftest(
    s: &BackendSpec,
    params: &SelftestParams,
    opts: &SpawnOptions,
    timeout: Duration,
) -> Result<SelftestOutcome, SpawnError> {
    crate::selftest::run_with(params, timeout, |payload| launch(s, opts, Some(payload)))
}

fn launch(s: &BackendSpec, opts: &SpawnOptions, payload: Option<&[u8]>) -> Result<SandboxChild, SpawnError> {
    validate(s)?;
    let probe = opts.probe.clone().unwrap_or_else(probe::probe);
    let fail = |m: String| SpawnError::FailClosed(m);
    let bwrap = opts.bwrap.clone().or_else(|| probe::find_in_path("bwrap")).filter(|b| b.is_file());
    let bwrap = bwrap.ok_or_else(|| fail(NEED_BWRAP.into()))?;
    let abi = probe.landlock_abi.ok_or_else(|| fail(NEED_LANDLOCK.into()))?;
    let mut argv = opts
        .scope
        .prefix(&unit_name(), &CgroupLimits::backend())
        .map_err(|why| fail(format!("{NO_CGROUP} ({why})")))?;
    let (mut layout, fds) = plan(s, opts, &bwrap)?;
    let dirs: Vec<PathBuf> = layout.rw.iter().map(|(host, _)| host.clone()).collect();
    let (bytes, entries) = decky_usage(&dirs)?;
    if bytes > QUOTA_BYTES || entries > QUOTA_ENTRIES {
        return Err(SpawnError::OverQuota(format!(
            "the Decky folders hold {bytes} bytes in {entries} entries, over {QUOTA_BYTES} bytes or {QUOTA_ENTRIES} entries"
        )));
    }
    layout.fsize = Some(QUOTA_BYTES - bytes);
    let token = payload.map(payload_pipe).transpose()?;
    argv.extend(command_line(&layout, token.as_ref().map(|t| t.as_raw_fd())));
    let keep: Vec<RawFd> = fds.iter().chain(&token).map(|fd| fd.as_raw_fd()).collect();
    let (child, line) = match attempt(&argv, &opts.scope.env(), None, opts.start_timeout, false, &keep)? {
        Attempt::Started(c, line) => (c, line),
        Attempt::NoStart { status, stderr } => {
            let first = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_owned();
            if first.starts_with("bwrap:") || first.starts_with("BATHYS-") {
                return Err(SpawnError::Launch { status, stderr });
            }
            opts.scope.refused(&first);
            return Err(fail(format!("{NO_CGROUP} ({first})")));
        }
    };
    let mut child = SandboxProcess { child, bwrap: true, status: None };
    if !(line.bwrap && line.seccomp && line.landlock_abi.is_some()) {
        let _ = child.kill();
        return Err(SpawnError::IsolationMismatch(format!("a backend needs bwrap, Landlock and seccomp: {line:?}")));
    }
    let reason = landlock_gaps(abi).into_iter().chain([probe.summary()]).collect::<Vec<_>>().join("; ");
    let report = IsolationReport::from_line(line, true, Some(reason));
    let c = &mut child.child;
    let (stdin, stdout, stderr) =
        (c.stdin.take().expect("piped"), c.stdout.take().expect("piped"), c.stderr.take().expect("piped"));
    Ok(SandboxChild { stdin, stdout, stderr, child, report })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn spec(dir: &Path) -> BackendSpec {
        BackendSpec {
            exec: dir.join("exec"),
            python: dir.join("python3.12"),
            bridge: dir.into(),
            package: dir.into(),
            name: "Battery Notes".into(),
            decky_dir: dir.join("decky"),
            files: None,
            user: "deck".into(),
            home: dir.join("home"),
            programs: vec!["/usr/bin/ffprobe".into(), "bin/hrir".into()],
            home_read: vec![".config/a.conf".into()],
            system_read: vec!["/proc/cmdline".into()],
        }
    }

    fn strs(v: &[OsString]) -> Vec<&str> {
        v.iter().map(|s| s.to_str().unwrap()).collect()
    }

    #[test]
    fn the_command_line_matches_the_spec() {
        let l = Layout {
            bwrap: "/usr/bin/bwrap".into(),
            disable_userns: true,
            tmp_size: Some(TMP_BYTES),
            ro: vec![
                ("/x/bathys-sandbox".into(), APP_EXEC.into()),
                ("/pkg".into(), "/home/deck/homebrew/plugins/n".into()),
            ],
            rw: vec![("/d/decky/settings".into(), "/home/deck/homebrew/settings/n".into())],
            data: vec![(5, "/etc/passwd".into())],
            fds: vec![(7, "/proc/cmdline".into())],
            exec: vec!["/usr/bin/python3.12".into()],
            reads: vec!["/dev".into(), "/proc/self".into()],
            programs: true,
            fsize: Some(42),
            argv: vec!["/usr/bin/python3.12".into(), "-I".into()],
        };
        assert_eq!(
            strs(&command_line(&l, Some(9))),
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
                "/x/bathys-sandbox",
                "/app/bathys-sandbox",
                "--ro-bind",
                "/pkg",
                "/home/deck/homebrew/plugins/n",
                "--bind",
                "/d/decky/settings",
                "/home/deck/homebrew/settings/n",
                "--ro-bind-data",
                "5",
                "/etc/passwd",
                "--ro-bind-try",
                "/etc/localtime",
                "/etc/localtime",
                "--ro-bind-try",
                "/etc/ld.so.cache",
                "/etc/ld.so.cache",
                "--proc",
                "/proc",
                "--ro-bind",
                "/dev/null",
                "/proc/sys/kernel/random/boot_id",
                "--dev",
                "/dev",
                "--size",
                "134217728",
                "--tmpfs",
                "/tmp",
                "--ro-bind-fd",
                "7",
                "/proc/cmdline",
                "--chdir",
                "/",
                "--",
                "/app/bathys-sandbox",
                "--native",
                "--programs",
                "--fsize",
                "42",
                "--read",
                "/app/bathys-sandbox",
                "--read",
                "/home/deck/homebrew/plugins/n",
                "--read",
                "/etc/passwd",
                "--read",
                "/proc/cmdline",
                "--read",
                "/etc/localtime",
                "--read",
                "/etc/ld.so.cache",
                "--read",
                "/dev",
                "--read",
                "/proc/self",
                "--write",
                "/home/deck/homebrew/settings/n",
                "--write",
                "/tmp",
                "--write",
                "/dev/null",
                "--exec",
                "/usr/bin/python3.12",
                "--selftest",
                "escape",
                "--token-fd",
                "9",
                "--",
                "/usr/bin/python3.12",
                "-I",
            ]
        );
        let v = command_line(&Layout { bwrap: "/b".into(), ..Layout::default() }, None);
        assert!(!strs(&v)
            .iter()
            .any(|a| ["--disable-userns", "--size", "--programs", "--fsize", "--selftest"].contains(a)));
    }

    #[test]
    fn a_bind_below_another_is_skipped() {
        let mut l = Layout::default();
        for p in [
            "/usr/lib/python3.12",
            "/usr/lib/python3.12/lib-dynload/x.so",
            "/usr/lib/x86_64-linux-gnu/libc.so.6",
            "/usr/lib/x86_64-linux-gnu/libc.so.6",
        ] {
            l.ro(Path::new(p), Path::new(p));
        }
        assert_eq!(l.ro.len(), 2);
    }

    #[test]
    fn decky_layout_and_env() {
        let s = spec(Path::new("/d"));
        assert_eq!(s.plugin_dir_inside(), Path::new("/home/deck/homebrew/plugins/Battery Notes"));
        assert_eq!(
            s.decky_dirs().map(|(h, i)| (h.display().to_string(), i.display().to_string())),
            [
                ("/d/decky/settings".into(), "/home/deck/homebrew/settings/Battery Notes".into()),
                ("/d/decky/runtime".into(), "/home/deck/homebrew/data/Battery Notes".into()),
                ("/d/decky/logs".into(), "/home/deck/homebrew/logs/Battery Notes".into()),
            ]
        );
        let env = s.env("1.0.0", "Alice, Bob");
        assert_eq!(env.len(), 13);
        assert_eq!(env["HOME"], "/home/deck");
        assert_eq!(env["DECKY_HOME"], "/home/deck/homebrew");
        assert_eq!(env["DECKY_PLUGIN_LOG"], "/home/deck/homebrew/logs/Battery Notes/plugin.log");
        assert_eq!((env["DECKY_PLUGIN_AUTHOR"].as_str(), env["USER"].as_str()), ("Alice, Bob", "deck"));
    }

    #[test]
    fn the_made_up_etc() {
        let [(passwd, p), (group, g)] = etc("deck", 1000, 4242);
        assert_eq!((passwd.as_str(), p), ("deck:x:1000:4242::/home/deck:/bin/sh\n", "/etc/passwd"));
        assert_eq!((group.as_str(), g), ("deck:x:4242:\n", "/etc/group"), "no host group has gid 4242");
        let [_, (group, _)] = etc("deck", 1000, 0);
        assert_eq!(group, "root:x:0:\n", "the host's name for the group, without its members");
    }

    #[test]
    fn names_and_paths_are_checked() {
        let d = tempfile::tempdir().unwrap();
        for f in ["exec", "python3.12"] {
            std::fs::write(d.path().join(f), b"x").unwrap();
        }
        validate(&spec(d.path())).unwrap();
        for (name, user) in
            [("a/b", "deck"), ("..", "deck"), ("", "deck"), ("n\u{7}", "deck"), ("n", "de:ck"), ("n", "a/b")]
        {
            let s = BackendSpec { name: name.into(), user: user.into(), ..spec(d.path()) };
            assert!(matches!(validate(&s), Err(SpawnError::InvalidSpec(_))), "{name:?} {user:?}");
        }
        assert!(is_segment(&"é".repeat(127)) && !is_segment(&"e".repeat(256)));
        for (programs, home_read, system_read) in [
            ("/usr/local/bin/x", "", ""),
            ("bin/../../x", "", ""),
            ("/usr/bin/../../etc/x", "", ""),
            ("", "../.ssh/id", ""),
            ("", "/etc/passwd", ""),
            ("", "", "etc/passwd"),
            ("", "", "/etc/../root/x"),
        ] {
            let list = |p: &str| p.split_terminator(' ').map(String::from).collect();
            let s = BackendSpec {
                programs: list(programs),
                home_read: list(home_read),
                system_read: list(system_read),
                ..spec(d.path())
            };
            assert!(validate(&s).is_err(), "{s:?}");
        }
    }

    #[test]
    fn health_names_what_is_missing() {
        let probe = |abi| crate::probe::probe_with(&crate::probe::ProbePaths::under(Path::new("/nonexistent")), abi);
        assert_eq!(unavailable(&probe(Some(6)), &Err("no bwrap".into())), Some(NEED_BWRAP));
        assert_eq!(unavailable(&probe(Some(6)), &Ok(())), None);
        assert_eq!(unavailable(&probe(None), &Ok(())), Some(NEED_LANDLOCK));
        assert_eq!(landlock_gaps(6), None);
        assert_eq!(
            landlock_gaps(5).unwrap(),
            "Landlock ABI 5 lacks rules for abstract unix sockets and signals outside the sandbox (ABI 6)"
        );
        assert!(landlock_gaps(2).unwrap().contains("truncation outside the writable folders (ABI 3), TCP bind"));
    }

    #[test]
    fn a_launch_fails_closed_without_bwrap_landlock_or_a_scope() {
        let d = tempfile::tempdir().unwrap();
        for f in ["exec", "python3.12", "bwrap"] {
            std::fs::write(d.path().join(f), b"x").unwrap();
        }
        let s = spec(d.path());
        let err = |bwrap: &str, abi, scope: Arc<dyn crate::launch::ScopeRunner>| {
            let probe = Some(crate::probe::probe_with(&crate::probe::ProbePaths::under(d.path()), abi));
            let o = SpawnOptions { bwrap: Some(d.path().join(bwrap)), probe, scope, ..SpawnOptions::default() };
            match spawn_backend(&s, &o) {
                Err(SpawnError::FailClosed(m)) => m,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(err("missing-bwrap", Some(6), Arc::new(crate::launch::NoScope)), NEED_BWRAP);
        assert_eq!(err("bwrap", None, Arc::new(crate::launch::NoScope)), NEED_LANDLOCK);
        assert_eq!(
            err("bwrap", Some(6), Arc::new(crate::launch::NoScope)),
            format!("{NO_CGROUP} (cgroup scopes disabled)")
        );
    }

    #[test]
    fn the_quota_walk_counts_without_following_symlinks() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        std::fs::create_dir_all(a.join("sub/deeper")).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("one"), vec![0; 1000]).unwrap();
        std::fs::write(a.join("sub/deeper/two"), vec![0; 24]).unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("big"), vec![0; 100_000]).unwrap();
        std::os::unix::fs::symlink(outside.path(), b.join("link")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("big"), a.join("file-link")).unwrap();
        // a: one, sub, deeper, two, file-link; b: link.
        assert_eq!(decky_usage(&[a, b]).unwrap(), (1024, 6));
    }

    /// A backend that makes and removes files and folders while hostd counts (§5.5) is counted again, not over its
    /// quota.
    #[test]
    fn the_quota_walk_starts_again_when_an_entry_goes() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().to_path_buf();
        let stop = Arc::new(AtomicBool::new(false));
        let churn = {
            let (dir, stop) = (dir.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    std::fs::write(dir.join("f"), "x").unwrap();
                    std::fs::create_dir(dir.join("d")).unwrap();
                    std::fs::remove_file(dir.join("f")).unwrap();
                    std::fs::remove_dir(dir.join("d")).unwrap();
                    std::thread::sleep(Duration::from_micros(50));
                }
            })
        };
        let failed = (0..2000).filter(|_| decky_usage(std::slice::from_ref(&dir)).is_err()).count();
        stop.store(true, Ordering::Relaxed);
        churn.join().unwrap();
        assert_eq!(failed, 0);
    }

    #[test]
    fn a_backend_scope_has_tasks_max() {
        assert_eq!(
            CgroupLimits::backend().properties(),
            ["MemoryMax=512M", "MemorySwapMax=0", "CPUQuota=50%", "CPUWeight=20", "IOWeight=20", "TasksMax=64"]
        );
    }

    #[test]
    fn the_interpreter_is_a_python3_n_with_its_stdlib() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("bin")).unwrap();
        std::fs::write(d.path().join("bin/python3.12"), "x").unwrap();
        std::fs::write(d.path().join("bin/python"), "x").unwrap();
        std::os::unix::fs::symlink("python3.12", d.path().join("bin/python3")).unwrap();
        let err = |p: &str| interpreter(&d.path().join(p)).err().unwrap();
        assert!(err("bin/python").contains("is not a python3.N binary"), "{}", err("bin/python"));
        assert!(err("bin/python3").contains("has no stdlib at"), "{}", err("bin/python3"));
        std::fs::create_dir_all(d.path().join("lib/python3.12")).unwrap();
        std::fs::write(d.path().join("lib/python3.12/os.py"), "").unwrap();
        assert!(err("bin/python3").contains("not an ELF file"), "past both checks: {}", err("bin/python3"));
        // The release's layout (§5.5): the stdlib in a zip, beside lib/python3.N/lib-dynload; both are bound.
        std::fs::remove_file(d.path().join("lib/python3.12/os.py")).unwrap();
        std::fs::create_dir(d.path().join("lib/python3.12/lib-dynload")).unwrap();
        std::fs::write(d.path().join("lib/python312.zip"), "").unwrap();
        std::fs::copy("/usr/bin/true", d.path().join("bin/python3.12")).unwrap();
        let lib = d.path().canonicalize().unwrap().join("lib");
        assert_eq!(
            interpreter(&d.path().join("bin/python3")).unwrap().stdlib,
            [lib.join("python3.12"), lib.join("python312.zip")]
        );
    }

    #[test]
    fn a_listing_is_kept_per_file_size_and_time() {
        let d = tempfile::tempdir().unwrap();
        let prog = d.path().join("prog");
        std::fs::write(&prog, "x").unwrap();
        let meta = std::fs::metadata(&prog).unwrap();
        let kept = vec![PathBuf::from("/usr/lib/kept.so")];
        LISTED
            .lock()
            .unwrap()
            .get_or_insert_with(HashMap::new)
            .insert((prog.clone(), meta.modified().ok(), 1), Some(kept.clone()));
        let libs = || {
            program_libs(
                &spec(d.path()),
                &Layout::default(),
                None,
                (&prog, Path::new("/usr/bin/prog")),
                &SpawnOptions::default(),
            )
        };
        assert_eq!(libs(), Some(kept), "listed before: nothing runs");
        std::fs::write(&prog, "xy").unwrap();
        assert_eq!(libs(), None, "another size: listed again (and no ELF, so not runnable)");
        let key = (prog.clone(), std::fs::metadata(&prog).unwrap().modified().ok(), 2);
        assert_eq!(LISTED.lock().unwrap().as_ref().unwrap().get(&key), Some(&None), "a failure is kept too");
    }
}
