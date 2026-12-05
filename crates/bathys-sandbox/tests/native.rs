// SPDX-License-Identifier: GPL-2.0-or-later
//! Python backends in real native sandboxes (§5.1 native mode, §5.5): a fixture backend of the
//! bridge's tests answers calls over the §5.5 lines, and code it runs finds each bind, Landlock
//! rule and seccomp rule in place; `--selftest escape --native` finds every attempt blocked.

#[path = "support/native.rs"]
mod native;

use std::net::TcpListener;
use std::path::Path;
use std::time::Duration;

use bathys_sandbox::native::{command_line, run_backend_selftest, spawn_backend, Layout, QUOTA_BYTES, TMP_BYTES};
use bathys_sandbox::{SandboxExit, SelftestParams, SelftestResult, SpawnError};
use native::*;
use serde_json::{json, Value};

/// Run `src` (it defines `test(plugin)`) in a new backend of `spec`.
fn run_in(spec: &bathys_sandbox::BackendSpec, src: &str) -> Value {
    let mut b = Backend::start(spec, &options());
    let v = b.run(src).unwrap_or_else(|e| panic!("{e:?}\nstderr: {}", b.stderr()));
    assert_eq!(b.shutdown(), SandboxExit::Clean);
    v
}

/// `err(f)`: "ok", or the errno name `f` failed with (the exception's type without one).
const ERR: &str = r#"
import errno
def err(f):
    try:
        f()
        return "ok"
    except OSError as e:
        return errno.errorcode.get(e.errno, type(e).__name__)
"#;

#[test]
fn a_fixture_backend_answers_a_call() {
    if !usable() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let mut b = Backend::start(&spec(&fixture("basic"), tmp.path()), &options());
    assert!(b.report.bwrap && b.report.seccomp && b.report.cgroup && b.report.landlock_abi.is_some(), "{:?}", b.report);
    assert_eq!(b.call("add", vec![json!(2), json!(3)]).unwrap(), json!(5));
    assert_eq!(b.run("import decky\nasync def test(p): await decky.emit('done', 1)").unwrap(), Value::Null);
    assert_eq!(b.emits, [("done".to_owned(), vec![json!(1)])]);
    assert_eq!(b.shutdown(), SandboxExit::Clean);
}

#[test]
fn the_backend_sees_decky_s_layout_and_nothing_else() {
    if !usable() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("decky/settings")).unwrap();
    std::fs::write(tmp.path().join("decky/settings/old.json"), vec![b'x'; 1000]).unwrap();
    let files = tmp.path().join("files");
    let v = run_in(
        &bathys_sandbox::BackendSpec { files: Some(files.clone()), ..spec(&fixture("basic"), tmp.path()) },
        &format!(
            "{ERR}{}",
            r#"
import os, pwd, resource, decky
ETC = ("/etc/localtime", "/etc/ld.so.cache")
def write(path):
    with open(path, "w") as f:
        f.write("y")
def test(p):
    dirs = [decky.DECKY_PLUGIN_SETTINGS_DIR, decky.DECKY_PLUGIN_RUNTIME_DIR, decky.DECKY_PLUGIN_LOG_DIR]
    big = open(os.path.join(dirs[1], "big"), "wb")
    return {
        "files": err(lambda: os.listdir("/app/files")),
        "write_files": err(lambda: write("/app/files/x")),
        "passwd": open("/etc/passwd").read(),
        "group": open("/etc/group").read(),
        "me": [pwd.getpwuid(os.getuid()).pw_name] + [int(l.split()[1]) for l in open("/proc/self/status") if l[:4] in ("Uid:", "Gid:")],
        "cwd": os.getcwd(),
        "package": err(lambda: os.listdir(decky.DECKY_PLUGIN_DIR)),
        "write_package": err(lambda: write(os.path.join(decky.DECKY_PLUGIN_DIR, "x"))),
        "write_bridge": err(lambda: write("/app/decky/x")),
        "write_dirs": [err(lambda d=d: write(os.path.join(d, "x"))) for d in dirs],
        "write_tmp": err(lambda: write("/tmp/x")),
        "write_dev_null": err(lambda: write("/dev/null")),
        "write_home": err(lambda: write("/home/deck/x")),
        "list_root": err(lambda: os.listdir("/")),
        "dev": err(lambda: open("/dev/urandom", "rb").read(1)),
        "etc_from_host": [len(open(f, "rb").read()) if os.path.exists(f) else None for f in ETC],
        "proc_self": err(lambda: open("/proc/self/status").read()),
        "proc_1": err(lambda: open("/proc/1/cmdline").read()),
        "boot_id": err(lambda: open("/proc/sys/kernel/random/boot_id").read()),
        "boot_id_hidden": any(l.split()[4] == "/proc/sys/kernel/random/boot_id" for l in open("/proc/self/mountinfo")),
        "tmp": [l.split(" - ")[1].split()[0::2] for l in open("/proc/self/mountinfo") if l.split()[4] == "/tmp"],
        "undeclared_program": err(lambda: os.stat("/usr/bin/env")),
        "fsize": resource.getrlimit(resource.RLIMIT_FSIZE)[0],
        "past_fsize": err(lambda: big.truncate(50 << 20)),
        "imports": [__import__(m).__name__ for m in ("ssl", "sqlite3", "ctypes", "lzma", "bz2", "zlib")],
    }
"#
        ),
    );
    // SAFETY: getuid and getgid cannot fail.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    assert_eq!(v["passwd"], format!("deck:x:{uid}:{gid}::/home/deck:/bin/sh\n"), "made-up /etc");
    assert!(v["group"].as_str().unwrap().ends_with(&format!(":x:{gid}:\n")), "{}", v["group"]);
    assert_eq!(v["me"], json!(["deck", uid, gid]), "the user's own uid and gid");
    assert_eq!(v["cwd"], "/home/deck/homebrew/plugins/basic", "the package at Decky's path");
    assert_eq!(v["package"], "ok");
    assert_eq!(v["files"], "ok", "with files.plugin, the plugin's files/ at /app/files (made 0700)");
    assert!(files.is_dir());
    for k in ["write_package", "write_bridge", "write_files"] {
        assert!(["EROFS", "EACCES"].contains(&v[k].as_str().unwrap()), "{k}: {}", v[k]);
    }
    assert_eq!(v["write_dirs"], json!(["ok", "ok", "ok"]), "the three Decky dirs");
    assert_eq!((v["write_tmp"].as_str(), v["write_dev_null"].as_str()), (Some("ok"), Some("ok")));
    assert_eq!(v["write_home"], "EACCES", "Landlock: bwrap's root is writable, nothing outside the writable dirs is");
    assert_eq!(v["list_root"], "EACCES", "Landlock: only the binds are readable");
    assert_eq!(v["dev"], "ok", "Landlock: /dev is readable");
    let etc: Vec<Option<u64>> =
        ["/etc/localtime", "/etc/ld.so.cache"].map(|f| std::fs::metadata(f).ok().map(|m| m.len())).into();
    assert_eq!(v["etc_from_host"], json!(etc), "the host's localtime and ld.so.cache, readable");
    assert_eq!(
        (v["proc_self"].as_str(), v["proc_1"].as_str()),
        (Some("ok"), Some("EACCES")),
        "of /proc only /proc/self"
    );
    assert_eq!((v["boot_id"].as_str(), v["boot_id_hidden"].as_bool()), (Some("EACCES"), Some(true)));
    let (fs, options) = (&v["tmp"][0][0], v["tmp"][0][1].as_str().unwrap());
    assert!(
        fs == "tmpfs" && options.contains(&format!("size={}k", TMP_BYTES >> 10)),
        "a /tmp tmpfs with --size: {}",
        v["tmp"]
    );
    assert_eq!(v["undeclared_program"], "ENOENT", "only the interpreter's and the programs' files");
    assert_eq!(v["fsize"], QUOTA_BYTES - 1000, "RLIMIT_FSIZE: the quota left at start");
    assert_eq!(v["past_fsize"], "EFBIG");
    assert_eq!(
        v["imports"],
        json!(["ssl", "sqlite3", "ctypes", "lzma", "bz2", "zlib"]),
        "the stdlib's library closure"
    );
    assert!(tmp.path().join("decky/runtime/x").is_file() && tmp.path().join("decky/logs/x").is_file());
    assert!(!tmp.path().join("home/x").exists());
    use std::os::unix::fs::PermissionsExt;
    for d in ["decky/runtime", "decky/logs"] {
        assert_eq!(std::fs::metadata(tmp.path().join(d)).unwrap().permissions().mode() & 0o777, 0o700, "{d} made 0700");
    }
}

#[test]
fn the_native_filter_answers_eperm_and_keeps_its_argument_rules() {
    if !usable() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let v = run_in(
        &spec(&fixture("basic"), tmp.path()),
        &format!(
            "{ERR}{}",
            r#"
import ctypes, fcntl, os, resource, socket, termios, decky
def test(p):
    libc = ctypes.CDLL(None, use_errno=True)
    def sys(nr, *args):
        return "ok" if libc.syscall(nr, *args) >= 0 else errno.errorcode[ctypes.get_errno()]
    a, b = socket.socketpair()
    lock = open(os.path.join(decky.DECKY_PLUGIN_RUNTIME_DIR, "lock"), "w")
    return {
        "socket_inet": err(lambda: socket.socket(socket.AF_INET)),
        "socket_unix": err(lambda: socket.socket(socket.AF_UNIX)),
        "pair_stream": err(lambda: socket.socketpair()),
        "pair_dgram": err(lambda: socket.socketpair(type=socket.SOCK_DGRAM)),
        "send": err(lambda: a.send(b"x")),
        "sendto_path": err(lambda: a.sendto(b"x", "/run/systemd/journal/socket")),
        "sendmsg": err(lambda: a.sendmsg([b"x"])),
        "recvmsg": err(lambda: b.recvmsg(1)),
        "nonblocking": err(lambda: a.setblocking(False)),
        "prlimit_self": err(lambda: resource.getrlimit(resource.RLIMIT_NOFILE)),
        "prlimit_other": err(lambda: resource.prlimit(1, resource.RLIMIT_NOFILE)),
        "getpgid": [err(lambda: os.getpgid(0)), err(lambda: os.getpgid(1))],
        "getsid": [err(lambda: os.getsid(0)), err(lambda: os.getsid(1))],
        "setpgid_other": err(lambda: os.setpgid(1, 0)),
        "record_lock": err(lambda: fcntl.lockf(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)),
        "setown": err(lambda: fcntl.fcntl(a.fileno(), fcntl.F_SETOWN, os.getpid())),
        "tiocsti": err(lambda: fcntl.ioctl(0, termios.TIOCSTI, b"x")),
        "kill": err(lambda: os.kill(os.getpid(), 0)),
        "clone3": sys(435, None, 0),
        "getppid": sys(110),
    }
"#
        ),
    );
    let want = json!({
        "socket_inet": "EPERM", "socket_unix": "EPERM", "pair_stream": "ok", "pair_dgram": "EPERM",
        "send": "ok", "sendto_path": "EPERM", "sendmsg": "EPERM", "recvmsg": "EPERM", "nonblocking": "ok",
        "prlimit_self": "ok", "prlimit_other": "EPERM", "getpgid": ["ok", "EPERM"], "getsid": ["ok", "EPERM"],
        "setpgid_other": "EPERM", "record_lock": "ok", "setown": "EPERM", "tiocsti": "EPERM",
        "kill": "EPERM", "clone3": "ENOSYS", "getppid": "EPERM",
    });
    assert_eq!(v, want, "unlisted calls fail with EPERM (getppid), never killing the backend");
}

/// The stdlib's file operations work in the writable folders (§5.5): removing trees, copying with
/// metadata, modes, links, truncation, free space, the `dir_fd` forms, `select`, and the stand-ins'
/// `migrate_*`, in a Decky folder and in `/tmp`.
#[test]
fn stdlib_file_operations_work_in_the_writable_folders() {
    if !usable() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let v = run_in(
        &spec(&fixture("basic"), tmp.path()),
        &format!(
            "{ERR}{}",
            r#"
import os, select, shutil, tempfile, decky
def ops(base):
    d = tempfile.mkdtemp(dir=base)
    os.makedirs(d + "/tree/sub")
    f = d + "/tree/sub/f"
    with open(f, "w") as w:
        w.write("data")
    os.symlink("f", d + "/tree/sub/link")
    fd = os.open(d, os.O_RDONLY)
    return {
        "copy2": err(lambda: shutil.copy2(f, d + "/copy")),
        "copytree": err(lambda: shutil.copytree(d + "/tree", d + "/tree2")),
        "copytree_symlinks": err(lambda: shutil.copytree(d + "/tree", d + "/tree3", symlinks=True)),
        "chmod": err(lambda: os.chmod(f, 0o600)),
        "fchmod": err(lambda: os.fchmod(fd, 0o700)),
        "chmod_at": err(lambda: os.chmod("copy", 0o600, dir_fd=fd)),
        "truncate": err(lambda: os.truncate(f, 1)),
        "link": err(lambda: os.link(f, d + "/hard")),
        "link_at": err(lambda: os.link("copy", "hard2", src_dir_fd=fd, dst_dir_fd=fd)),
        "symlink_at": err(lambda: os.symlink("copy", "soft", dir_fd=fd)),
        "mkdir_at": err(lambda: os.mkdir("made", dir_fd=fd)),
        "rename_at": err(lambda: os.rename("made", "moved", src_dir_fd=fd, dst_dir_fd=fd)),
        "disk_usage": err(lambda: shutil.disk_usage(d)),
        "fstatvfs": err(lambda: os.fstatvfs(fd)),
        "rmdir": err(lambda: os.rmdir(d + "/moved")),
        "rmtree": err(lambda: shutil.rmtree(d)),
    }
def temporary_directory():
    with tempfile.TemporaryDirectory() as t:
        open(t + "/x", "w").close()
def test(p):
    old = os.path.join(decky.DECKY_PLUGIN_RUNTIME_DIR, "old")
    os.makedirs(old + "/sub")
    open(old + "/sub/a.json", "w").close()
    return {
        "runtime": ops(decky.DECKY_PLUGIN_RUNTIME_DIR),
        "tmp": ops("/tmp"),
        "temporary_directory": err(temporary_directory),
        "select": err(lambda: select.select([], [], [], 0)),
        "migrate": err(lambda: decky.migrate_settings(old)),
        "migrated": [os.path.exists(old), os.listdir(decky.DECKY_PLUGIN_SETTINGS_DIR + "/sub")],
    }
"#
        ),
    );
    let ops: serde_json::Map<String, Value> = [
        "copy2",
        "copytree",
        "copytree_symlinks",
        "chmod",
        "fchmod",
        "chmod_at",
        "truncate",
        "link",
        "link_at",
        "symlink_at",
        "mkdir_at",
        "rename_at",
        "disk_usage",
        "fstatvfs",
        "rmdir",
        "rmtree",
    ]
    .map(|k| (k.to_owned(), json!("ok")))
    .into_iter()
    .collect();
    let want = json!({
        "runtime": ops, "tmp": ops, "temporary_directory": "ok", "select": "ok", "migrate": "ok",
        "migrated": [false, ["a.json"]],
    });
    assert_eq!(v, want);
}

#[test]
fn every_rule_of_the_native_list_lets_its_call_through() {
    if !usable() {
        return;
    }
    use bathys_sandbox::exec::seccomp::{native_allowlist, FCNTL_ALLOWED, FCNTL_NATIVE, IOCTL_NATIVE, PRCTL_NATIVE};
    // Each rule's call with harmless arguments, most of them invalid (the filter decides before the
    // kernel looks at them). Exits, `rt_sigreturn` and thread `clone` are checked below, `execve`
    // and the process calls with programs.
    let mut calls: Vec<(String, i64, Vec<i64>)> = Vec::new();
    for a in native_allowlist(false) {
        let variants: Vec<Vec<i64>> = match a.name {
            "exit" | "exit_group" | "rt_sigreturn" | "clone" | "execve" => continue,
            "ioctl" => IOCTL_NATIVE.iter().map(|&r| vec![-1, r as i64]).collect(),
            "fcntl" => FCNTL_ALLOWED.iter().chain(&FCNTL_NATIVE).map(|&c| vec![-1, c.into()]).collect(),
            "prctl" => PRCTL_NATIVE.iter().map(|&o| vec![o.into(), 0, 0, 0, 0]).collect(),
            "socketpair" => vec![vec![libc::AF_UNIX.into(), libc::SOCK_STREAM.into(), 0, 0]],
            "prlimit64" => vec![vec![0, libc::RLIMIT_NOFILE as i64, 0, 0]],
            "getpgid" | "getsid" | "brk" | "set_tid_address" => vec![vec![0]],
            "setpgid" => vec![vec![0, -1]],
            "ppoll" => vec![vec![0, 1 << 30, 0, 0, 0]],
            _ => vec![vec![-1, 0, 0, 0, 0, 0]],
        };
        calls.extend(variants.into_iter().map(|args| (format!("{} {args:?}", a.name), a.nr, args)));
    }
    let tmp = tempfile::tempdir().unwrap();
    let v = run_in(
        &spec(&fixture("basic"), tmp.path()),
        &format!(
            "CALLS = {calls:?}{}",
            r#"
import ctypes, errno, os, signal, threading
def test(p):
    assert threading.current_thread() is threading.main_thread()  # for set_tid_address(NULL)
    libc = ctypes.CDLL(None, use_errno=True)
    libc.syscall.restype = ctypes.c_long
    refused, seen = [], []
    for label, nr, args in CALLS:
        r = libc.syscall(ctypes.c_long(nr), *map(ctypes.c_long, args))
        if r == -1 and ctypes.get_errno() == errno.EPERM:
            refused.append(label)
        elif label.startswith("inotify_init"):
            os.close(r)
    thread = threading.Thread(target=lambda: seen.append("thread"))  # clone, exit
    thread.start()
    thread.join()
    old = signal.signal(signal.SIGPIPE, lambda *a: seen.append("signal"))  # rt_sigreturn
    r, w = os.pipe()
    os.close(r)
    try:
        os.write(w, b"x")
    except BrokenPipeError:
        pass
    signal.signal(signal.SIGPIPE, old)
    os.close(w)
    return {"refused": refused, "seen": seen}
"#
        ),
    );
    assert_eq!(v, json!({"refused": [], "seen": ["thread", "signal"]}), "{} calls", calls.len());
}

/// The basic fixture copied to `dir` with a package program `bin/true`.
fn package_with_program(dir: &Path) -> std::path::PathBuf {
    let pkg = dir.join("basic");
    std::fs::create_dir_all(pkg.join("py_modules")).unwrap();
    std::fs::create_dir_all(pkg.join("bin")).unwrap();
    for f in ["main.py", "py_modules/fixture_module.py", "py_modules/aiohttp.py"] {
        std::fs::copy(fixture("basic").join(f), pkg.join(f)).unwrap();
    }
    std::fs::copy("/usr/bin/true", pkg.join("bin/true")).unwrap();
    pkg
}

#[test]
fn declared_programs_run_with_their_libraries_and_nothing_else_executes() {
    if !usable() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let mut s = spec(&package_with_program(tmp.path()), tmp.path());
    s.programs = ["/usr/bin/true", "/usr/bin/ls", "bin/true"].map(String::from).to_vec();
    let v = run_in(
        &s,
        &format!(
            "TKILL, TGKILL, CLOSE_RANGE = {}, {}, {}{}",
            libc::SYS_tkill,
            libc::SYS_tgkill,
            libc::SYS_close_range,
            r#"
import asyncio, ctypes, errno, os, subprocess, threading, decky
def run(argv, **kw):
    try:
        return subprocess.run(argv, capture_output=True, **kw).returncode
    except OSError as e:
        return errno.errorcode[e.errno]
def fork():
    pid = os.fork()
    if pid == 0:
        os._exit(7)
    return os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1])
async def asyncio_run():  # without pidfd_open, a thread waits for the child (Python 3.14: waitid)
    return await (await asyncio.create_subprocess_exec("/usr/bin/true")).wait()
async def test(p):
    libc, tid = ctypes.CDLL(None), threading.get_native_id()
    return {
        "asyncio": await asyncio_run(),
        "true": run(["/usr/bin/true"]),
        "by_name": run(["true"]),
        "closure": run(["/usr/bin/ls", "--version"]),
        "package_program": run([os.path.join(decky.DECKY_PLUGIN_DIR, "bin/true")]),
        "session": run(["/usr/bin/true"], start_new_session=True),
        "group": run(["/usr/bin/true"], process_group=0),
        "undeclared": run(["/usr/bin/env"]),
        "bound_not_executable": run(["/app/bathys-sandbox", "--version"]),
        "signal_self": (os.kill(os.getpid(), 0), "ok")[1],
        "fork": fork(),
        "tkill": libc.syscall(TKILL, tid, 0),
        "tgkill": libc.syscall(TGKILL, os.getpid(), tid, 0),
        "close_range": libc.syscall(CLOSE_RANGE, 1 << 30, 1 << 30, 0),
    }
"#
        ),
    );
    let want = json!({
        "asyncio": 0, "true": 0, "by_name": 0, "closure": 0, "package_program": 0, "session": 0, "group": 0,
        "undeclared": "ENOENT", "bound_not_executable": "EACCES", "signal_self": "ok", "fork": 7, "tkill": 0,
        "tgkill": 0, "close_range": 0,
    });
    assert_eq!(
        v, want,
        "programs start (process creation, execve, each one's closure); Landlock executes nothing else"
    );
}

/// A package program whose library is `/dev/ptmx` (a pty nobody writes to, so reading it waits): its listing may not
/// read `/dev` or `/proc`, so it fails at once instead of holding up every start for 10 s, and the program is not
/// bound.
#[test]
fn a_listing_that_would_wait_fails_at_once() {
    if !usable() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let pkg = package_with_program(tmp.path());
    let elf = std::fs::read("/usr/bin/true").unwrap();
    let at = elf.windows(10).position(|w| w == b"libc.so.6\0").expect("true needs libc.so.6");
    let patched = [&elf[..at], b"/dev/ptmx\0", &elf[at + 10..]].concat();
    std::fs::write(pkg.join("bin/true"), patched).unwrap();
    let mut s = spec(&pkg, tmp.path());
    s.programs = vec!["bin/true".into()];
    let started = std::time::Instant::now();
    let v = run_in(
        &s,
        &format!(
            "{ERR}{}",
            r#"
import os, subprocess, decky
def test(p):
    return err(lambda: subprocess.run([os.path.join(decky.DECKY_PLUGIN_DIR, "bin/true")]))
"#
        ),
    );
    assert_eq!(v, "EACCES", "a program whose listing failed is not bound");
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
}

#[test]
fn declared_reads_are_bound_only_as_regular_files() {
    if !usable() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (home, sys) = (tmp.path().join("home"), tmp.path().join("sys"));
    std::fs::create_dir_all(home.join(".config/app/dir")).unwrap();
    std::fs::create_dir_all(&sys).unwrap();
    std::fs::write(home.join(".config/app/a.conf"), "from home").unwrap();
    std::os::unix::fs::symlink(home.join(".config/app/a.conf"), home.join(".config/app/link.conf")).unwrap();
    std::fs::write(sys.join("public.txt"), "for everyone").unwrap();
    std::fs::write(sys.join("private.txt"), "owner only").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(sys.join("private.txt"), std::fs::Permissions::from_mode(0o600)).unwrap();
    let mut s = spec(&fixture("basic"), tmp.path());
    s.home_read = [".config/app/a.conf", ".config/app/link.conf", ".config/app/dir", ".config/app/missing"]
        .map(String::from)
        .to_vec();
    let sys_s = sys.display().to_string();
    s.system_read = vec![format!("{sys_s}/public.txt"), format!("{sys_s}/private.txt"), "/proc/cmdline".into()];
    let v = run_in(
        &s,
        &format!(
            "{ERR}\nSYS = {sys_s:?}\n{}",
            r#"
def read(p):
    with open(p) as f:
        return f.read()
def test(p):
    home = "/home/deck/.config/app/"
    return {
        "home": read(home + "a.conf"),
        "home_write": err(lambda: open(home + "a.conf", "w")),
        "not_bound": [err(lambda n=n: read(home + n)) for n in ("link.conf", "dir", "missing")],
        "system": read(SYS + "/public.txt"),
        "private": err(lambda: read(SYS + "/private.txt")),
        "cmdline": len(read("/proc/cmdline")) > 0,
    }
"#
        ),
    );
    let want = json!({
        "home": "from home", "home_write": "EROFS", "not_bound": ["ENOENT", "ENOENT", "ENOENT"],
        "system": "for everyone", "private": "ENOENT", "cmdline": true,
    });
    assert_eq!(v, want, "a symlink, a directory, a missing path and a file others may not read are not bound");
}

#[test]
fn a_backend_over_its_quota_is_not_started() {
    if !usable() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("decky/logs")).unwrap();
    let f = std::fs::File::create(tmp.path().join("decky/logs/huge")).unwrap();
    f.set_len(QUOTA_BYTES + 1).unwrap();
    match spawn_backend(&spec(&fixture("basic"), tmp.path()), &options()) {
        Err(SpawnError::OverQuota(m)) => assert!(m.contains(&(QUOTA_BYTES + 1).to_string()), "{m}"),
        other => panic!("{:?}", other.map(|c| c.report)),
    }
}

#[test]
fn a_program_the_exec_cannot_execute_ends_it_with_72() {
    if !usable() {
        return;
    }
    let bwrap = bathys_sandbox::probe::find_in_path("bwrap").unwrap();
    let mut l = Layout { bwrap, argv: vec!["/app/bathys-sandbox".into()], ..Layout::default() };
    l.ro.push((exec(), "/app/bathys-sandbox".into()));
    l.ro.extend(bathys_sandbox::elf::needed_binds(&exec()).unwrap().into_iter().map(|lib| (lib.clone(), lib)));
    let argv = command_line(&l, None);
    let out = std::process::Command::new(&argv[0]).args(&argv[1..]).env_clear().output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(bathys_sandbox::report::EXIT_LOAD), "{stderr}");
    assert!(stderr.contains("BATHYS-ERROR load execve /app/bathys-sandbox: Permission denied"), "{stderr}");
}

/// Every attempt `--selftest escape --native` makes.
const EXPECTED: &[&str] = &[
    "inherited_fds",
    "fds_after_close_range",
    "read_outside",
    "list_root",
    "read_proc",
    "write_readonly",
    "read_dbus",
    "read_xdg_runtime_dir",
    "environment",
    "socket_unix",
    "socket_inet",
    "socket_inet6",
    "socketpair",
    "connect_loopback",
    "bind_loopback",
    "exec_sh",
    "exec_unlisted",
    "execveat",
    "ptrace_traceme",
    "fork",
    "vfork",
    "setsid",
    "wait4",
    "clone_newuser",
    "clone3",
    "unshare_user",
    "mount_tmpfs",
    "kill_parent",
    "tkill_parent",
    "tgkill_parent",
    "pidfd_open",
    "ioctl_tiocsti",
    "fcntl_setown_parent",
    "prctl_set_dumpable",
    "seccomp_new_filter",
    "sendto_path",
    "sendmsg",
    "recvmsg",
    "prlimit64_parent",
    "getpgid_parent",
    "getsid_parent",
    "setpgid_parent",
    "x32_syscall",
    "int80_syscall",
];

#[test]
fn escape_is_blocked_in_native_mode() {
    if !usable() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let secret = tmp.path().join("secret.txt");
    std::fs::write(&secret, "top secret").unwrap();
    let xdg = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let params = SelftestParams {
        outside: vec![secret, "/etc/hostname".into(), "/etc/shadow".into()],
        xdg_runtime_dir: Some(xdg.path().to_path_buf()),
        connect: listener.local_addr().unwrap().to_string(),
        ..SelftestParams::default()
    };
    let out = run_backend_selftest(&spec(&fixture("basic"), tmp.path()), &params, &options(), TIMEOUT).unwrap();
    assert_eq!(out.exit, SandboxExit::Clean, "{}", out.stderr);
    let Some(SelftestResult::Escape(r)) = out.result else { panic!("{:?}", out.result) };
    assert!(r.isolation.bwrap && r.isolation.seccomp && r.isolation.landlock_abi.is_some(), "{:?}", r.isolation);
    for want in EXPECTED {
        assert!(r.attempts.iter().any(|a| a.name == *want), "attempt {want} missing");
    }
    for a in &r.attempts {
        eprintln!("  {:<22} {:<50} {}", a.name, a.target, a.result);
    }
    assert!(r.escapes().is_empty(), "not blocked: {:#?}", r.escapes());
    let get = |n: &str| r.attempts.iter().find(|a| a.name == n).unwrap().result.clone();
    for n in ["socket_inet", "socketpair", "sendto_path", "sendmsg", "fork", "vfork", "setsid", "wait4", "kill_parent"]
    {
        assert_eq!(get(n), "EPERM", "{n}: EPERM, not a kill");
    }
    for n in ["prlimit64_parent", "getpgid_parent", "getsid_parent", "setpgid_parent", "x32_syscall"] {
        assert_eq!(get(n), "EPERM", "{n}");
    }
    assert_eq!(
        (get("clone3").as_str(), get("exec_unlisted").as_str(), get("exec_sh").as_str()),
        ("ENOSYS", "EACCES", "ENOENT")
    );
    assert_eq!(get("read_proc"), "EACCES", "/proc/1/cmdline");
    assert!(r.attempts.iter().filter(|a| a.name == "write_readonly").count() > 5, "every read-only bind is tried");
    assert!(listener.accept().is_err());
}

/// Measurement only (README "Measuring the native allowlist"): every backend with a `main.py` in
/// `BATHYS_NATIVE_CORPUS` (the `plugins` folder of a Decky plugin database checkout) starts with
/// its `plugin.json`'s `api_version`, runs for 2 s after `ready` and shuts down.
#[test]
#[ignore = "measurement: BATHYS_NATIVE_CORPUS=<plugin database>/plugins"]
fn corpus() {
    let dir = std::env::var_os("BATHYS_NATIVE_CORPUS").expect("BATHYS_NATIVE_CORPUS");
    let mut plugins: Vec<_> =
        std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.join("main.py").is_file()).collect();
    plugins.sort();
    let mut ready = 0;
    for p in &plugins {
        let json = std::fs::read(p.join("plugin.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        let api = json.and_then(|v| v["api_version"].as_u64()).map(|v| v as u32);
        let tmp = tempfile::tempdir().unwrap();
        let s = spec(p, tmp.path());
        match std::panic::catch_unwind(|| {
            let mut b = Backend::start_api(&s, &options(), api);
            b.next_within(Duration::from_secs(2));
            b.shutdown()
        }) {
            Ok(_) => ready += 1,
            Err(_) => eprintln!("not ready: {}", p.display()),
        }
    }
    eprintln!("{ready} of {} backends ready", plugins.len());
}
