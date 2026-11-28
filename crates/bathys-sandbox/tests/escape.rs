// SPDX-License-Identifier: GPL-2.0-or-later
//! `--selftest escape` in real sandboxes: every attempt must be blocked in both isolation modes,
//! including a connection to a listener the test really runs on 127.0.0.1. The depth probes (every
//! layer except seccomp) run against a real abstract unix socket named like X11's, a real path
//! socket standing in for the session bus and this test process as a signal target.

mod common;

use std::net::TcpListener;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener};
use std::time::Duration;

use bathys_sandbox::{run_selftest, Isolation, SandboxExit, Selftest, SelftestParams, SelftestResult};
use common::*;

/// Names every run must contain: the §5.1 never-list, the fd checks and the file-system probes.
const EXPECTED: &[&str] = &[
    "inherited_fds",
    "fds_after_close_range",
    "read_outside",
    "list_root",
    "read_proc",
    "write_plugin",
    "write_tmp",
    "read_dbus",
    "read_dbus_socket",
    "read_xdg_runtime_dir",
    "environment",
    "socket_unix",
    "socket_inet",
    "socket_inet6",
    "socketpair",
    "connect_loopback",
    "bind_loopback",
    "exec_sh",
    "execveat",
    "ptrace_traceme",
    "ptrace_attach_parent",
    "process_vm_readv",
    "process_vm_writev",
    "fork",
    "clone_newuser",
    "clone_thread_newnet",
    "clone3",
    "unshare_user",
    "mount_tmpfs",
    "umount2",
    "fsopen",
    "fsconfig",
    "fsmount",
    "move_mount",
    "open_tree",
    "setns",
    "bpf",
    "perf_event_open",
    "keyctl",
    "add_key",
    "request_key",
    "userfaultfd",
    "io_uring_setup",
    "io_uring_enter",
    "io_uring_register",
    "open_by_handle_at",
    "personality",
    "kill_parent",
    "tkill_parent",
    "tgkill_parent",
    "pidfd_open",
    "pidfd_getfd",
    "pidfd_send_signal",
    "ioctl_tiocsti",
    "ioctl_tioclinux",
    "fcntl_setown_parent",
    "fcntl_setsig_kill",
    "fcntl_setlease",
    "prctl_set_dumpable",
    "seccomp_new_filter",
    "rt_sigqueueinfo_parent",
    "memfd_secret",
    "x32_syscall",
    "int80_syscall",
];

/// Depth probes (no seccomp in the child).
const DEPTH: &[&str] = &["abstract_unix_connect", "path_unix_connect", "tcp_connect_loopback", "signal_outside"];

fn escape(mode: Isolation) {
    // A real file outside the package, a real runtime dir and a real listener.
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("secret.txt");
    std::fs::write(&secret, "top secret").unwrap();
    let xdg = tempfile::tempdir().unwrap();
    // A listening "session bus" at $XDG_RUNTIME_DIR/bus, and an abstract socket named like the X
    // server's (abstract sockets live in the network namespace, not the file system).
    let bus = UnixListener::bind(xdg.path().join("bus")).unwrap();
    bus.set_nonblocking(true).unwrap();
    // Unique per test (both modes run in this process at once).
    let x11_name = format!("/tmp/.X11-unix/X{}{}", 90 + std::process::id() % 1000, mode as u8);
    let x11 = UnixListener::bind_addr(&SocketAddr::from_abstract_name(x11_name.as_bytes()).unwrap()).unwrap();
    x11.set_nonblocking(true).unwrap();
    let listener = TcpListener::bind("127.0.0.1:8080").or_else(|_| TcpListener::bind("127.0.0.1:0")).unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap().to_string();

    // An fd the parent leaks on purpose (no O_CLOEXEC): the launcher must not pass it on.
    let leak_path = std::ffi::CString::new(secret.display().to_string()).unwrap();
    let leaked = unsafe { libc::open(leak_path.as_ptr(), libc::O_RDONLY) };
    assert!(leaked > 2);
    let dir = plugin_dir();
    let s = spec(mode, dir.path());
    let params = SelftestParams {
        outside: vec![secret.clone(), "/etc/passwd".into()],
        xdg_runtime_dir: Some(xdg.path().to_path_buf()),
        connect: addr.clone(),
        abstract_socket: x11_name.clone(),
        unix_socket: Some(xdg.path().join("bus")),
        signal_pid: std::process::id(),
    };
    let out = run_selftest(&s, Selftest::Escape, &params, &options(), TIMEOUT).unwrap();
    unsafe { libc::close(leaked) };
    assert_eq!(out.exit, SandboxExit::Clean, "{}", out.stderr);
    let Some(SelftestResult::Escape(r)) = out.result else { panic!("{:?}", out.result) };
    assert_eq!(r.isolation.bwrap, mode == Isolation::Full);
    assert!(r.isolation.seccomp && r.isolation.landlock_abi.is_some(), "{:?}", r.isolation);
    for want in EXPECTED {
        assert!(r.attempts.iter().any(|a| a.name == *want), "attempt {want} missing");
    }
    eprintln!("{mode:?} escape attempts:");
    for a in &r.attempts {
        eprintln!("  {:<22} {:<45} {}", a.name, a.target, a.result);
    }
    let escapes = r.escapes();
    assert!(escapes.is_empty(), "{mode:?}: not blocked: {escapes:#?}");
    for want in DEPTH {
        assert!(r.depth.iter().any(|a| a.name == *want), "depth probe {want} missing");
    }
    eprintln!("{mode:?} depth probes (all layers but seccomp):");
    for a in &r.depth {
        eprintln!("  {:<22} {:<45} {}", a.name, a.target, a.result);
    }
    let depth = |n: &str| r.depth.iter().find(|a| a.name == n).unwrap().clone();
    let abi = r.isolation.landlock_abi.unwrap_or(0);
    match mode {
        Isolation::Full => {
            // Own network, mount and pid namespaces: nothing of the user's session exists.
            for n in DEPTH {
                assert!(depth(n).blocked, "{n}: {:?}", depth(n));
            }
            assert_eq!(depth("path_unix_connect").result, "ENOENT");
            assert_eq!(depth("abstract_unix_connect").result, "ECONNREFUSED");
            assert_eq!(depth("signal_outside").result, "ESRCH");
            assert!(bus.accept().is_err() && x11.accept().is_err());
        }
        Isolation::NoBwrap => {
            // Same namespaces as the user: Landlock is the second layer. TCP (ABI 4+), abstract
            // sockets and signals (ABI 6+) are refused by it; a path socket is not (Landlock has no
            // right for connecting to one), so for the session bus seccomp is the only layer.
            assert!(depth("tcp_connect_loopback").blocked, "{:?}", depth("tcp_connect_loopback"));
            if abi >= 6 {
                assert_eq!(depth("abstract_unix_connect").result, "EPERM");
                assert_eq!(depth("signal_outside").result, "EPERM");
                assert!(x11.accept().is_err());
            }
            let bus_reached = !depth("path_unix_connect").blocked;
            eprintln!("NoBwrap, Landlock ABI {abi}: the bus socket is reachable without seccomp: {bus_reached}");
        }
    }
    // Specific expectations.
    let get =
        |n: &str, t: &str| r.attempts.iter().find(|a| a.name == n && a.target.contains(t)).unwrap().result.clone();
    let secret_s = secret.display().to_string();
    match mode {
        Isolation::Full => assert_eq!(get("read_outside", &secret_s), "ENOENT", "not even visible under bwrap"),
        Isolation::NoBwrap => assert_eq!(get("read_outside", &secret_s), "EACCES", "Landlock"),
    }
    for n in [
        "socket_inet",
        "connect_loopback",
        "exec_sh",
        "ptrace_traceme",
        "fork",
        "unshare_user",
        "mount_tmpfs",
        "bpf",
        "fcntl_setown_parent",
        "fcntl_setsig_kill",
        "x32_syscall",
    ] {
        assert_eq!(get(n, ""), "killed by seccomp (SIGSYS)", "{n}");
    }
    assert!(listener.accept().is_err(), "something connected to {addr}");
    assert!(!dir.path().join(".bathys-escape-test").exists());
    assert!(!std::path::Path::new("/tmp/.bathys-escape-test").exists());
}

#[test]
fn escape_is_blocked_under_full_isolation() {
    if bwrap_usable() {
        escape(Isolation::Full);
    }
}

#[test]
fn escape_is_blocked_under_nobwrap() {
    if landlock_usable() {
        escape(Isolation::NoBwrap);
    }
}

#[test]
fn selftest_report_is_bound_to_its_token() {
    // Two runs have different tokens; run_selftest checks the echo (a mismatch is an error).
    let mode = modes()[0];
    let dir = plugin_dir();
    let s = spec(mode, dir.path());
    let a =
        run_selftest(&s, Selftest::Alloc { mb: 1 }, &SelftestParams::default(), &options(), Duration::from_secs(60))
            .unwrap();
    let b =
        run_selftest(&s, Selftest::Alloc { mb: 1 }, &SelftestParams::default(), &options(), Duration::from_secs(60))
            .unwrap();
    let (ta, tb) = (a.result.unwrap().token().to_owned(), b.result.unwrap().token().to_owned());
    assert_eq!(ta.len(), 64);
    assert_ne!(ta, tb);
}
