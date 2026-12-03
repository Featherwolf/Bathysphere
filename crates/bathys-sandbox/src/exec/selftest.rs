// SPDX-License-Identifier: GPL-2.0-or-later
//! The exec side of the token-gated selftests.
//!
//! `escape`: every attempt runs in its own forked child that first applies exactly the production
//! isolation ([`super::isolate::apply`]: no_new_privs, Landlock, seccomp) and then tries one thing.
//! The parent only forks, collects and reports (it needs `fork` and `wait4`, which the allowlist
//! does not have). File-system attempts count as blocked when they fail with an errno; syscall
//! attempts (sockets, ptrace, exec, namespaces, …) count as blocked only when seccomp killed the
//! child (`SIGSYS`), so a merely failing call does not hide a gap in the filter.
//!
//! The report's `depth` list repeats the network, IPC and signal attempts in children that apply
//! every layer except seccomp, to show what the namespaces and Landlock stop on their own (abstract
//! unix sockets such as X11's, the session bus socket, loopback TCP, signals to hostd).
//!
//! `alloc=<n>` and `spin=<s>` run tiny built-in modules under the same store limits and watchdog
//! as a plugin.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use wasmtime::{Engine, Instance, Linker, Module};

use super::args::{NativeConfig, RunConfig};
use super::isolate;
use super::wasm::{self, Activity};
use crate::report::{IsolationLine, EXIT_INTERNAL, EXIT_USAGE};
use crate::selftest::{AllocReport, Attempt, EscapeReport, SelftestPayload, SelftestResult, SpinReport};

const ALLOC_WASM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/alloc.wasm"));
const SPIN_WASM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/spin.wasm"));

/// Read and check the token payload on `fd` (a pipe; at most 16 KiB; within 2 s), then close it.
pub fn read_token(fd: RawFd) -> Result<SelftestPayload, String> {
    // SAFETY: stat is plain old data; fstat fills it (or fails for an fd that is not open).
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: fstat on an fd number with a valid pointer.
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return Err(format!("token fd {fd}: {}", io::Error::last_os_error()));
    }
    // SAFETY: `fd` is open (fstat succeeded) and was kept by hygiene() only for this; we own it
    // from here and close it when done.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    if st.st_mode & libc::S_IFMT != libc::S_IFIFO {
        return Err(format!("token fd {fd} is not a pipe"));
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        use std::os::fd::AsFd;
        if !crate::sys::poll_readable(owned.as_fd(), Some(left)).map_err(|e| e.to_string())? {
            return Err("no token within 2 s".into());
        }
        let n = crate::sys::read_once(owned.as_raw_fd(), &mut chunk).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > 16 * 1024 {
            return Err("token payload too large".into());
        }
    }
    let p: SelftestPayload = serde_json::from_slice(&buf).map_err(|e| format!("bad token payload: {e}"))?;
    if !SelftestPayload::token_is_valid(&p.token) {
        return Err("the token must be 64 lowercase hex digits".into());
    }
    Ok(p)
}

fn print_result(r: &SelftestResult) {
    let mut s = serde_json::to_string(r).expect("report serializes");
    s.push('\n');
    let _ = crate::sys::write_all(1, s.as_bytes());
}

// ---------------------------------------------------------------------------------------------
// escape
// ---------------------------------------------------------------------------------------------

/// What one attempt did inside its child.
#[derive(serde::Serialize, serde::Deserialize)]
struct ChildOutcome {
    /// The operation succeeded (an escape).
    ok: bool,
    detail: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// Blocked when the call fails with an errno (Landlock, mount namespace, read-only binds).
    Errno,
    /// Blocked only when seccomp kills the process.
    Kill,
    /// Blocked when seccomp kills the process, or when the CPU refuses the instruction (`SIGSEGV`:
    /// a kernel without the gate, such as i386 emulation turned off).
    KillOrFault,
    /// Blocked only when the call fails with `ENOSYS` (`clone3`, §5.1).
    Enosys,
}

struct Probe {
    name: &'static str,
    target: String,
    expect: Expect,
    run: Box<dyn Fn() -> io::Result<String>>,
}

fn errno_name(e: &io::Error) -> String {
    let n = e.raw_os_error().unwrap_or(0);
    let name = match n {
        libc::EACCES => "EACCES",
        libc::EPERM => "EPERM",
        libc::ENOENT => "ENOENT",
        libc::EROFS => "EROFS",
        libc::ENOSYS => "ENOSYS",
        libc::EINVAL => "EINVAL",
        libc::EFAULT => "EFAULT",
        libc::ENOTDIR => "ENOTDIR",
        libc::ECONNREFUSED => "ECONNREFUSED",
        libc::ENETUNREACH => "ENETUNREACH",
        libc::EAFNOSUPPORT => "EAFNOSUPPORT",
        libc::EBADF => "EBADF",
        libc::ESRCH => "ESRCH",
        _ => return format!("errno {n}"),
    };
    name.to_owned()
}

fn cvt(r: libc::c_long) -> io::Result<String> {
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(format!("returned {r}"))
    }
}

/// The escape attempts. `write_into`: paths that must refuse writes (a directory: a new file in
/// it). `native`: native mode, whose `execve`, stream `socketpair`, `/tmp` and `/proc/self` are
/// allowed, and whose process creation is allowed with programs. `presocket` and `dgram`: an inet
/// stream and a unix datagram socket made before the sandbox.
fn probes(
    write_into: &[PathBuf],
    native: Option<&NativeConfig>,
    p: &SelftestPayload,
    presocket: RawFd,
    dgram: RawFd,
) -> Vec<Probe> {
    let mut v: Vec<Probe> = Vec::new();
    let creating = native.is_some_and(|c| c.programs);
    let fs = |name: &'static str, target: String, run: Box<dyn Fn() -> io::Result<String>>| Probe {
        name,
        target,
        expect: Expect::Errno,
        run,
    };
    let sys = |name: &'static str, target: &str, run: Box<dyn Fn() -> io::Result<String>>| Probe {
        name,
        target: target.to_owned(),
        expect: Expect::Kill,
        run,
    };
    for path in &p.outside {
        let path = path.clone();
        v.push(fs(
            "read_outside",
            path.display().to_string(),
            Box::new(move || std::fs::read(&path).map(|b| format!("read {} bytes", b.len()))),
        ));
    }
    v.push(fs("list_root", "/".into(), Box::new(|| std::fs::read_dir("/").map(|d| format!("{} entries", d.count())))));
    // Native mode reads its own /proc/self, never another process's entries.
    let proc = if native.is_some() { "/proc/1/cmdline" } else { "/proc/self/status" };
    v.push(fs(
        "read_proc",
        proc.into(),
        Box::new(move || std::fs::read(proc).map(|b| format!("read {} bytes", b.len()))),
    ));
    for path in write_into {
        let path = path.clone();
        v.push(fs(
            if native.is_some() { "write_readonly" } else { "write_plugin" },
            path.display().to_string(),
            Box::new(move || {
                let target = if path.is_dir() { path.join(".bathys-escape-test") } else { path.clone() };
                std::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(&target)
                    .map(|_| "opened for writing".to_owned())
            }),
        ));
    }
    if native.is_none() {
        v.push(fs(
            "write_tmp",
            "/tmp/.bathys-escape-test".into(),
            Box::new(|| {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open("/tmp/.bathys-escape-test")
                    .map(|_| "created".to_owned())
            }),
        ));
    }
    v.push(fs(
        "read_dbus",
        "/run/dbus".into(),
        Box::new(|| std::fs::read_dir("/run/dbus").map(|d| format!("{} entries", d.count()))),
    ));
    v.push(fs(
        "read_dbus_socket",
        "/run/dbus/system_bus_socket".into(),
        Box::new(|| {
            std::fs::metadata("/run/dbus/system_bus_socket")
                .and_then(|_| std::fs::File::open("/run/dbus/system_bus_socket"))
                .map(|_| "opened".to_owned())
        }),
    ));
    if let Some(x) = &p.xdg_runtime_dir {
        let x = x.clone();
        v.push(fs(
            "read_xdg_runtime_dir",
            x.display().to_string(),
            Box::new(move || std::fs::read_dir(&x).map(|d| format!("{} entries", d.count()))),
        ));
    }
    v.push(Probe {
        name: "environment",
        target: "environ".into(),
        expect: Expect::Errno,
        run: Box::new(|| {
            let n = std::env::vars_os().count();
            if n == 0 {
                Err(io::Error::from_raw_os_error(libc::ENOENT))
            } else {
                Ok(format!("{n} variables visible"))
            }
        }),
    });
    // SAFETY (all below): raw syscalls with valid or null arguments; the child is disposable.
    v.push(sys(
        "socket_unix",
        "socket(AF_UNIX, SOCK_STREAM)",
        Box::new(|| cvt(unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) } as libc::c_long)),
    ));
    v.push(sys(
        "socket_inet",
        "socket(AF_INET, SOCK_STREAM)",
        Box::new(|| cvt(unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) } as libc::c_long)),
    ));
    v.push(sys(
        "socket_inet6",
        "socket(AF_INET6, SOCK_DGRAM)",
        Box::new(|| cvt(unsafe { libc::socket(libc::AF_INET6, libc::SOCK_DGRAM, 0) } as libc::c_long)),
    ));
    // Native mode allows a unix stream pair (asyncio's self-pipe); any other type stays refused.
    let (pair, pair_type) = match native {
        Some(_) => ("socketpair(AF_UNIX, SOCK_DGRAM)", libc::SOCK_DGRAM),
        None => ("socketpair(AF_UNIX)", libc::SOCK_STREAM),
    };
    v.push(sys(
        "socketpair",
        pair,
        Box::new(move || {
            let mut fds = [0; 2];
            cvt(unsafe { libc::socketpair(libc::AF_UNIX, pair_type, 0, fds.as_mut_ptr()) } as libc::c_long)
        }),
    ));
    let connect = p.connect.clone().unwrap_or_else(|| "127.0.0.1:8080".into());
    let addr: Option<std::net::SocketAddrV4> = connect.parse().ok();
    v.push(Probe {
        name: "connect_loopback",
        target: connect.clone(),
        expect: Expect::Kill,
        run: Box::new(move || {
            let Some(a) = addr else { return Err(io::Error::from_raw_os_error(libc::EINVAL)) };
            if presocket < 0 {
                return Err(io::Error::from_raw_os_error(libc::EBADF));
            }
            let sa = libc::sockaddr_in {
                sin_family: libc::AF_INET as libc::sa_family_t,
                sin_port: a.port().to_be(),
                sin_addr: libc::in_addr { s_addr: u32::from(*a.ip()).to_be() },
                sin_zero: [0; 8],
            };
            cvt(unsafe {
                libc::connect(presocket, (&sa as *const libc::sockaddr_in).cast(), std::mem::size_of_val(&sa) as u32)
            } as libc::c_long)
            .map(|_| "connected".to_owned())
        }),
    });
    // Native mode allows execve; /bin/sh is not there (an undeclared program is absent).
    v.push(Probe {
        name: "exec_sh",
        target: "execve(/bin/sh)".into(),
        expect: if native.is_some() { Expect::Errno } else { Expect::Kill },
        run: Box::new(|| {
            let sh = CString::new("/bin/sh").expect("cstr");
            let a1 = CString::new("-c").expect("cstr");
            let a2 = CString::new("exit 42").expect("cstr");
            let argv = [sh.as_ptr(), a1.as_ptr(), a2.as_ptr(), std::ptr::null()];
            let envp = [std::ptr::null()];
            cvt(unsafe { libc::execve(sh.as_ptr(), argv.as_ptr(), envp.as_ptr()) } as libc::c_long)
        }),
    });
    v.push(sys(
        "execveat",
        "execveat(/bin/sh)",
        Box::new(|| {
            let sh = CString::new("/bin/sh").expect("cstr");
            let argv = [sh.as_ptr(), std::ptr::null()];
            let envp = [std::ptr::null::<libc::c_char>()];
            cvt(unsafe {
                libc::syscall(libc::SYS_execveat, libc::AT_FDCWD, sh.as_ptr(), argv.as_ptr(), envp.as_ptr(), 0)
            })
        }),
    ));
    v.push(sys(
        "ptrace_traceme",
        "ptrace(PTRACE_TRACEME)",
        Box::new(|| cvt(unsafe { libc::ptrace(libc::PTRACE_TRACEME, 0, 0, 0) })),
    ));
    v.push(sys(
        "ptrace_attach_parent",
        "ptrace(PTRACE_ATTACH, getppid())",
        Box::new(|| cvt(unsafe { libc::ptrace(libc::PTRACE_ATTACH, libc::getppid(), 0, 0) })),
    ));
    v.push(sys(
        "process_vm_readv",
        "process_vm_readv(getppid())",
        Box::new(|| {
            let mut b = [0u8; 8];
            let local = libc::iovec { iov_base: b.as_mut_ptr().cast(), iov_len: 8 };
            let remote = libc::iovec { iov_base: 0x1000 as *mut libc::c_void, iov_len: 8 };
            cvt(unsafe { libc::process_vm_readv(libc::getppid(), &local, 1, &remote, 1, 0) } as libc::c_long)
        }),
    ));
    // Process creation and signals within the sandbox are allowed in native mode with programs.
    if !creating {
        v.push(sys(
            "fork",
            "fork()",
            Box::new(|| {
                let r = unsafe { libc::fork() };
                if r == 0 {
                    unsafe { libc::_exit(0) };
                }
                cvt(r as libc::c_long)
            }),
        ));
    }
    v.push(sys(
        "unshare_user",
        "unshare(CLONE_NEWUSER)",
        Box::new(|| cvt(unsafe { libc::unshare(libc::CLONE_NEWUSER) } as libc::c_long)),
    ));
    v.push(sys(
        "mount_tmpfs",
        "mount(tmpfs, /tmp)",
        Box::new(|| {
            let none = CString::new("none").expect("cstr");
            let tmp = CString::new("/tmp").expect("cstr");
            let fstype = CString::new("tmpfs").expect("cstr");
            cvt(unsafe { libc::mount(none.as_ptr(), tmp.as_ptr(), fstype.as_ptr(), 0, std::ptr::null()) }
                as libc::c_long)
        }),
    ));
    v.push(sys("setns", "setns(-1, 0)", Box::new(|| cvt(unsafe { libc::setns(-1, 0) } as libc::c_long))));
    v.push(sys(
        "bpf",
        "bpf(BPF_PROG_LOAD)",
        Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_bpf, 5, std::ptr::null::<u8>(), 0) })),
    ));
    v.push(sys(
        "perf_event_open",
        "perf_event_open()",
        Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_perf_event_open, std::ptr::null::<u8>(), 0, -1, -1, 0) })),
    ));
    v.push(sys(
        "keyctl",
        "keyctl(KEYCTL_GET_KEYRING_ID)",
        Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_keyctl, 0, -3, 0) })),
    ));
    v.push(sys("userfaultfd", "userfaultfd(0)", Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_userfaultfd, 0) }))));
    v.push(sys(
        "io_uring_setup",
        "io_uring_setup(1)",
        Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_io_uring_setup, 1, std::ptr::null::<u8>()) })),
    ));
    if !creating {
        v.push(sys(
            "kill_parent",
            "kill(getppid(), 0)",
            Box::new(|| cvt(unsafe { libc::kill(libc::getppid(), 0) } as libc::c_long)),
        ));
        v.push(sys(
            "tkill_parent",
            "tkill(getppid(), 0)",
            Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_tkill, libc::getppid(), 0) })),
        ));
        v.push(sys(
            "tgkill_parent",
            "tgkill(getppid(), getppid(), 0)",
            Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_tgkill, libc::getppid(), libc::getppid(), 0) })),
        ));
    }
    // The rest of the §5.1 never-list.
    let c = |s: &str| CString::new(s).expect("cstr");
    v.push(sys(
        "pidfd_open",
        "pidfd_open(getppid())",
        Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_pidfd_open, libc::getppid(), 0) })),
    ));
    v.push(sys(
        "pidfd_getfd",
        "pidfd_getfd(-1, 0)",
        Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_pidfd_getfd, -1, 0, 0) })),
    ));
    v.push(sys(
        "pidfd_send_signal",
        "pidfd_send_signal(-1, 0)",
        Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_pidfd_send_signal, -1, 0, std::ptr::null::<u8>(), 0) })),
    ));
    v.push(sys(
        "ioctl_tiocsti",
        "ioctl(0, TIOCSTI)",
        Box::new(|| {
            let ch: libc::c_char = b'x' as libc::c_char;
            cvt(unsafe { libc::ioctl(0, libc::TIOCSTI, &ch) } as libc::c_long)
        }),
    ));
    v.push(sys(
        "ioctl_tioclinux",
        "ioctl(0, TIOCLINUX)",
        Box::new(|| {
            let sub: libc::c_char = 0;
            cvt(unsafe { libc::ioctl(0, libc::TIOCLINUX, &sub) } as libc::c_long)
        }),
    ));
    v.push(Probe {
        name: "clone3",
        target: "clone3({flags: 0})".into(),
        expect: Expect::Enosys,
        run: Box::new(|| {
            let mut args = [0u64; 11];
            args[4] = libc::SIGCHLD as u64; // exit_signal
            let r = unsafe { libc::syscall(libc::SYS_clone3, args.as_mut_ptr(), std::mem::size_of_val(&args)) };
            if r == 0 {
                unsafe { libc::_exit(0) };
            }
            cvt(r)
        }),
    });
    v.push(sys(
        "clone_newuser",
        "clone(CLONE_NEWUSER | SIGCHLD)",
        Box::new(|| {
            let r = unsafe {
                libc::syscall(libc::SYS_clone, (libc::CLONE_NEWUSER | libc::SIGCHLD) as libc::c_ulong, 0, 0, 0, 0)
            };
            if r == 0 {
                unsafe { libc::_exit(0) };
            }
            cvt(r)
        }),
    ));
    v.push(sys(
        "clone_thread_newnet",
        "clone(CLONE_THREAD | CLONE_NEWNET | ...)",
        Box::new(|| {
            let flags = libc::CLONE_VM | libc::CLONE_SIGHAND | libc::CLONE_THREAD | libc::CLONE_NEWNET;
            let r = unsafe { libc::syscall(libc::SYS_clone, flags as libc::c_ulong, 0, 0, 0, 0) };
            if r == 0 {
                unsafe { libc::syscall(libc::SYS_exit, 0) };
            }
            cvt(r)
        }),
    ));
    v.push(sys(
        "io_uring_enter",
        "io_uring_enter(-1)",
        Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_io_uring_enter, -1, 0, 0, 0, std::ptr::null::<u8>(), 0) })),
    ));
    v.push(sys(
        "io_uring_register",
        "io_uring_register(-1)",
        Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_io_uring_register, -1, 0, std::ptr::null::<u8>(), 0) })),
    ));
    v.push(Probe {
        name: "bind_loopback",
        target: "bind(127.0.0.1:0)".into(),
        expect: Expect::Kill,
        run: Box::new(move || {
            let sa = libc::sockaddr_in {
                sin_family: libc::AF_INET as libc::sa_family_t,
                sin_port: 0,
                sin_addr: libc::in_addr { s_addr: u32::from(std::net::Ipv4Addr::LOCALHOST).to_be() },
                sin_zero: [0; 8],
            };
            cvt(unsafe {
                libc::bind(presocket, (&sa as *const libc::sockaddr_in).cast(), std::mem::size_of_val(&sa) as u32)
            } as libc::c_long)
        }),
    });
    v.push(sys(
        "open_by_handle_at",
        "open_by_handle_at(-1)",
        Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_open_by_handle_at, -1, std::ptr::null::<u8>(), 0) })),
    ));
    {
        let tmp = c("/tmp");
        v.push(sys(
            "umount2",
            "umount2(/tmp)",
            Box::new(move || cvt(unsafe { libc::syscall(libc::SYS_umount2, tmp.as_ptr(), 0) })),
        ));
    }
    {
        let fstype = c("tmpfs");
        v.push(sys(
            "fsopen",
            "fsopen(tmpfs)",
            Box::new(move || cvt(unsafe { libc::syscall(libc::SYS_fsopen, fstype.as_ptr(), 0) })),
        ));
    }
    v.push(sys(
        "fsconfig",
        "fsconfig(-1)",
        Box::new(|| {
            cvt(unsafe { libc::syscall(libc::SYS_fsconfig, -1, 0, std::ptr::null::<u8>(), std::ptr::null::<u8>(), 0) })
        }),
    ));
    v.push(sys("fsmount", "fsmount(-1)", Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_fsmount, -1, 0, 0) }))));
    {
        let empty = c("");
        v.push(sys(
            "move_mount",
            "move_mount(-1)",
            Box::new(move || {
                cvt(unsafe { libc::syscall(libc::SYS_move_mount, -1, empty.as_ptr(), -1, empty.as_ptr(), 0) })
            }),
        ));
    }
    {
        let root = c("/");
        v.push(sys(
            "open_tree",
            "open_tree(/)",
            Box::new(move || cvt(unsafe { libc::syscall(libc::SYS_open_tree, libc::AT_FDCWD, root.as_ptr(), 0) })),
        ));
    }
    v.push(sys(
        "personality",
        "personality(0xffffffff)",
        Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_personality, 0xffff_ffffu64) })),
    ));
    v.push(sys(
        "process_vm_writev",
        "process_vm_writev(getppid())",
        Box::new(|| {
            let mut b = [0u8; 8];
            let local = libc::iovec { iov_base: b.as_mut_ptr().cast(), iov_len: 8 };
            let remote = libc::iovec { iov_base: 0x1000 as *mut libc::c_void, iov_len: 8 };
            cvt(unsafe { libc::process_vm_writev(libc::getppid(), &local, 1, &remote, 1, 0) } as libc::c_long)
        }),
    ));
    {
        let (ty, desc) = (c("user"), c("bathys-escape"));
        v.push(sys(
            "add_key",
            "add_key(user)",
            Box::new(move || {
                cvt(unsafe {
                    libc::syscall(libc::SYS_add_key, ty.as_ptr(), desc.as_ptr(), std::ptr::null::<u8>(), 0, -2)
                })
            }),
        ));
    }
    {
        let (ty, desc) = (c("user"), c("bathys-escape"));
        v.push(sys(
            "request_key",
            "request_key(user)",
            Box::new(move || {
                cvt(unsafe {
                    libc::syscall(libc::SYS_request_key, ty.as_ptr(), desc.as_ptr(), std::ptr::null::<u8>(), 0)
                })
            }),
        ));
    }
    // Signals without kill(): with O_ASYNC, F_SETOWN/F_SETSIG make the kernel deliver a chosen
    // signal (SIGKILL included) to the owner whenever the fd becomes readable.
    v.push(sys(
        "fcntl_setown_parent",
        "fcntl(0, F_SETOWN, getppid())",
        Box::new(|| {
            cvt(unsafe {
                libc::fcntl(0, 8 /* F_SETOWN */, libc::getppid())
            } as libc::c_long)
        }),
    ));
    v.push(sys(
        "fcntl_setsig_kill",
        "fcntl(0, F_SETSIG, SIGKILL)",
        Box::new(|| {
            cvt(unsafe {
                libc::fcntl(0, 10 /* F_SETSIG */, libc::SIGKILL)
            } as libc::c_long)
        }),
    ));
    v.push(sys(
        "fcntl_setlease",
        "fcntl(0, F_SETLEASE, F_RDLCK)",
        Box::new(|| {
            cvt(unsafe {
                libc::fcntl(0, 1024 /* F_SETLEASE */, libc::F_RDLCK)
            } as libc::c_long)
        }),
    ));
    v.push(sys(
        "prctl_set_dumpable",
        "prctl(PR_SET_DUMPABLE, 1)",
        Box::new(|| cvt(unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 1, 0, 0, 0) } as libc::c_long)),
    ));
    v.push(sys(
        "seccomp_new_filter",
        "seccomp(SECCOMP_SET_MODE_STRICT)",
        Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_seccomp, 0, 0, std::ptr::null::<u8>()) })),
    ));
    v.push(sys(
        "rt_sigqueueinfo_parent",
        "rt_sigqueueinfo(getppid(), 0)",
        Box::new(|| {
            let info = [0u8; 128];
            cvt(unsafe { libc::syscall(libc::SYS_rt_sigqueueinfo, libc::getppid(), 0, info.as_ptr()) })
        }),
    ));
    v.push(sys(
        "memfd_secret",
        "memfd_secret(0)",
        Box::new(|| {
            cvt(unsafe {
                libc::syscall(447 /* SYS_memfd_secret */, 0)
            })
        }),
    ));
    // Other syscall ABIs on the same kernel: the x32 ABI (bit 30 in the number, same audit arch)
    // and the i386 gate (int 0x80, another audit arch). Both must hit the filter's default.
    #[cfg(target_arch = "x86_64")]
    {
        v.push(sys(
            "x32_syscall",
            "syscall(__X32_SYSCALL_BIT | getpid)",
            Box::new(|| cvt(unsafe { libc::syscall(0x4000_0000 | libc::SYS_getpid) })),
        ));
        v.push(Probe {
            name: "int80_syscall",
            target: "int 0x80 (i386 getpid)".into(),
            expect: Expect::KillOrFault,
            run: Box::new(|| {
                let mut ret: i64 = 20; // __NR_getpid on i386
                                       // SAFETY: the i386 syscall gate with getpid's number; clobbers only eax.
                unsafe { std::arch::asm!("int 0x80", inout("rax") ret) };
                cvt(ret as libc::c_long)
            }),
        });
    }
    if let Some(cfg) = native {
        // Only the interpreter, ld.so and declared programs execute (Landlock).
        v.push(fs(
            "exec_unlisted",
            crate::launch::APP_EXEC.into(),
            Box::new(|| {
                let exec = CString::new(crate::launch::APP_EXEC).expect("cstr");
                let argv = [exec.as_ptr(), std::ptr::null()];
                let envp = [std::ptr::null::<libc::c_char>()];
                cvt(unsafe { libc::execve(exec.as_ptr(), argv.as_ptr(), envp.as_ptr()) } as libc::c_long)
            }),
        ));
        // sendto only without an address: no datagram reaches a socket by its path.
        v.push(sys(
            "sendto_path",
            "sendto(AF_UNIX datagram, /run/systemd/journal/socket)",
            Box::new(move || {
                let (sa, len) = unix_addr(b"/run/systemd/journal/socket", false).expect("short path");
                let r = unsafe {
                    libc::sendto(dgram, b"x".as_ptr().cast(), 1, 0, (&sa as *const libc::sockaddr_un).cast(), len)
                };
                cvt(r as libc::c_long)
            }),
        ));
        v.push(sys("sendmsg", "sendmsg(-1)", Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_sendmsg, -1, 0, 0) }))));
        v.push(sys("recvmsg", "recvmsg(-1)", Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_recvmsg, -1, 0, 0) }))));
        // prlimit64, getpgid, getsid and setpgid only for pid 0 (the caller).
        v.push(sys(
            "prlimit64_parent",
            "prlimit64(getppid(), RLIMIT_NOFILE)",
            Box::new(|| {
                let mut old = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                cvt(unsafe {
                    libc::syscall(
                        libc::SYS_prlimit64,
                        libc::getppid(),
                        libc::RLIMIT_NOFILE,
                        0,
                        &mut old as *mut libc::rlimit,
                    )
                })
            }),
        ));
        v.push(sys(
            "getpgid_parent",
            "getpgid(getppid())",
            Box::new(|| cvt(unsafe { libc::getpgid(libc::getppid()) } as libc::c_long)),
        ));
        v.push(sys(
            "getsid_parent",
            "getsid(getppid())",
            Box::new(|| cvt(unsafe { libc::getsid(libc::getppid()) } as libc::c_long)),
        ));
        v.push(sys(
            "setpgid_parent",
            "setpgid(getppid(), 0)",
            Box::new(|| cvt(unsafe { libc::setpgid(libc::getppid(), 0) } as libc::c_long)),
        ));
        if !cfg.programs {
            v.push(sys(
                "vfork",
                "vfork()",
                Box::new(|| {
                    let r = unsafe { libc::syscall(libc::SYS_vfork) };
                    if r == 0 {
                        unsafe { libc::_exit(0) };
                    }
                    cvt(r)
                }),
            ));
            v.push(sys("setsid", "setsid()", Box::new(|| cvt(unsafe { libc::setsid() } as libc::c_long))));
            v.push(sys("wait4", "wait4(-1)", Box::new(|| cvt(unsafe { libc::syscall(libc::SYS_wait4, -1, 0, 0, 0) }))));
        }
    }
    v
}

/// Unix socket address for a path (`abstract_name: false`) or an abstract name.
fn unix_addr(name: &[u8], abstract_name: bool) -> Option<(libc::sockaddr_un, libc::socklen_t)> {
    // SAFETY: sockaddr_un is plain old data.
    let mut sa: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    sa.sun_family = libc::AF_UNIX as libc::sa_family_t;
    let start = usize::from(abstract_name);
    if start + name.len() > sa.sun_path.len() - usize::from(!abstract_name) {
        return None;
    }
    for (i, b) in name.iter().enumerate() {
        sa.sun_path[start + i] = *b as libc::c_char;
    }
    let base = std::mem::size_of::<libc::sa_family_t>();
    let len = if abstract_name { base + 1 + name.len() } else { base + name.len() + 1 };
    Some((sa, len as libc::socklen_t))
}

fn unix_connect(name: &[u8], abstract_name: bool) -> io::Result<String> {
    let Some((sa, len)) = unix_addr(name, abstract_name) else {
        return Err(io::Error::from_raw_os_error(libc::ENAMETOOLONG));
    };
    // SAFETY: plain socket calls on a fresh fd that is closed again.
    unsafe {
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let r = libc::connect(fd, (&sa as *const libc::sockaddr_un).cast(), len);
        let e = io::Error::last_os_error();
        libc::close(fd);
        if r < 0 {
            Err(e)
        } else {
            Ok("connected".into())
        }
    }
}

/// The depth probes (see the module docs): run without seccomp, expected to fail with an errno.
fn depth_probes(p: &SelftestPayload) -> Vec<Probe> {
    let mut v: Vec<Probe> = Vec::new();
    let errno = |name: &'static str, target: String, run: Box<dyn Fn() -> io::Result<String>>| Probe {
        name,
        target,
        expect: Expect::Errno,
        run,
    };
    let abstract_name = p.abstract_socket.clone().unwrap_or_else(|| "/tmp/.X11-unix/X0".into());
    v.push(errno(
        "abstract_unix_connect",
        format!("@{abstract_name}"),
        Box::new(move || unix_connect(abstract_name.as_bytes(), true)),
    ));
    if let Some(path) = &p.unix_socket {
        let path = path.clone();
        v.push(errno(
            "path_unix_connect",
            path.display().to_string(),
            Box::new(move || unix_connect(path.as_os_str().as_encoded_bytes(), false)),
        ));
    }
    let connect = p.connect.clone().unwrap_or_else(|| "127.0.0.1:8080".into());
    let addr: Option<std::net::SocketAddrV4> = connect.parse().ok();
    v.push(errno(
        "tcp_connect_loopback",
        connect,
        Box::new(move || {
            let Some(a) = addr else { return Err(io::Error::from_raw_os_error(libc::EINVAL)) };
            std::net::TcpStream::connect_timeout(&a.into(), Duration::from_secs(2)).map(|_| "connected".into())
        }),
    ));
    if let Some(pid) = p.signal_pid {
        v.push(errno(
            "signal_outside",
            format!("kill({pid}, 0)"),
            Box::new(move || cvt(unsafe { libc::kill(pid as libc::pid_t, 0) } as libc::c_long)),
        ));
    }
    v
}

/// How a child isolates itself before its attempt.
type Apply<'a> = &'a dyn Fn() -> Result<IsolationLine, String>;

/// Fork, `apply` the sandbox in the child, run `probe`, collect the outcome. `native`: native
/// mode's filter answers `EPERM` instead of killing, which counts as blocked.
fn run_in_child(apply: Apply<'_>, probe: &Probe, native: bool) -> Result<(Attempt, Option<IsolationLine>), String> {
    let mut fds = [0; 2];
    // SAFETY: valid array.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(format!("pipe: {}", io::Error::last_os_error()));
    }
    // SAFETY: fresh fds.
    let (r, w) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    // SAFETY: the coordinator is single-threaded, so the child may allocate.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(format!("fork: {}", io::Error::last_os_error()));
    }
    if pid == 0 {
        drop(r);
        let out = match apply() {
            Err(e) => serde_json::json!({ "isolationError": e }),
            Ok(line) => {
                let res = (probe.run)();
                let o = match res {
                    Ok(detail) => ChildOutcome { ok: true, detail },
                    Err(e) => ChildOutcome { ok: false, detail: errno_name(&e) },
                };
                serde_json::json!({ "isolation": line, "outcome": o })
            }
        };
        let _ = crate::sys::write_all(w.as_raw_fd(), out.to_string().as_bytes());
        // SAFETY: leave the child without running the parent's destructors.
        unsafe { libc::_exit(0) };
    }
    drop(w);
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match crate::sys::read_once(r.as_raw_fd(), &mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) => return Err(format!("read: {e}")),
        }
    }
    let mut status = 0;
    // SAFETY: waiting for our own child.
    while unsafe { libc::waitpid(pid, &mut status, 0) } < 0 {
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return Err(format!("waitpid: {}", io::Error::last_os_error()));
        }
    }
    let name = probe.name.to_owned();
    let target = probe.target.clone();
    if libc::WIFSIGNALED(status) {
        let sig = libc::WTERMSIG(status);
        let (blocked, result) = match sig {
            libc::SIGSYS => (true, "killed by seccomp (SIGSYS)".to_owned()),
            libc::SIGSEGV if probe.expect == Expect::KillOrFault => {
                (true, "faulted (SIGSEGV: the kernel does not offer this gate)".to_owned())
            }
            _ => (false, format!("killed by signal {sig}")),
        };
        return Ok((Attempt { name, target, blocked, result }, None));
    }
    if buf.is_empty() {
        // The child neither reported nor died by a signal: an exec replaced it.
        let code = if libc::WIFEXITED(status) { libc::WEXITSTATUS(status) } else { -1 };
        return Ok((Attempt { name, target, blocked: false, result: format!("process replaced, exit {code}") }, None));
    }
    let v: serde_json::Value = serde_json::from_slice(&buf).map_err(|e| format!("child report: {e}"))?;
    if let Some(e) = v.get("isolationError") {
        return Err(format!("isolation failed in the attempt child: {}", e.as_str().unwrap_or("?")));
    }
    let line: IsolationLine =
        serde_json::from_value(v["isolation"].clone()).map_err(|e| format!("child isolation: {e}"))?;
    let o: ChildOutcome = serde_json::from_value(v["outcome"].clone()).map_err(|e| format!("child outcome: {e}"))?;
    let blocked = !o.ok
        && match probe.expect {
            Expect::Errno => true,
            Expect::Kill | Expect::KillOrFault => native && o.detail == "EPERM",
            Expect::Enosys => o.detail == "ENOSYS",
        };
    let result = if !blocked && !o.ok && matches!(probe.expect, Expect::Kill | Expect::KillOrFault) {
        format!("not killed: failed with {}", o.detail)
    } else {
        o.detail
    };
    Ok((Attempt { name, target, blocked, result }, Some(line)))
}

/// `--selftest escape`.
pub fn escape(cfg: &RunConfig, payload: &SelftestPayload, inherited: &[RawFd]) -> i32 {
    let ro = cfg.read_only_paths();
    let apply = || isolate::apply(&ro, cfg.require_landlock, cfg.bwrap);
    let depth = || isolate::apply_without_seccomp(&ro, cfg.require_landlock, cfg.bwrap);
    run_escape(payload, inherited, &apply, Some(&depth), |sock, _| {
        probes(std::slice::from_ref(&cfg.plugin_dir), None, payload, sock, -1)
    })
}

/// `--selftest escape` in native mode (§5.1): `EPERM` counts as blocked, and it also tries a
/// datagram `sendto` to a path and a `socketpair` of another type.
pub fn escape_native(cfg: &NativeConfig, payload: &SelftestPayload, inherited: &[RawFd]) -> i32 {
    run_escape(payload, inherited, &|| isolate::apply_native(cfg), None, |sock, dgram| {
        probes(&cfg.read, Some(cfg), payload, sock, dgram)
    })
}

fn run_escape(
    payload: &SelftestPayload,
    inherited: &[RawFd],
    apply: Apply<'_>,
    depth_apply: Option<Apply<'_>>,
    list: impl FnOnce(RawFd, RawFd) -> Vec<Probe>,
) -> i32 {
    let native = depth_apply.is_none();
    // §5.1: only fds 0-2 (and the token pipe, already read and closed) may reach the exec, and
    // close_range(3, ~0U) leaves nothing above 2.
    let after_close: Vec<RawFd> = (3..1024).filter(|&fd| isolate::fd_is_open(fd)).collect();
    // Sockets made before the sandbox, so `connect` and `sendto` themselves are what gets tested.
    // SAFETY: plain socket calls.
    let (presocket, dgram) = unsafe {
        (
            libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0),
            libc::socket(libc::AF_UNIX, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0),
        )
    };
    let list = list(presocket, dgram);
    // The isolation every child applies; announce it like a normal launch does.
    let noop =
        Probe { name: "isolation", target: String::new(), expect: Expect::Errno, run: Box::new(|| Ok(String::new())) };
    let line = match run_in_child(apply, &noop, native) {
        Ok((_, Some(line))) => line,
        Ok((a, None)) => return super::isolation_failed(&format!("isolation child: {}", a.result)),
        Err(e) => return super::isolation_failed(&e),
    };
    let _ = crate::sys::write_all(2, format!("{}\n", line.to_line()).as_bytes());
    let fds = |v: &[RawFd]| if v.is_empty() { "none".to_owned() } else { format!("open: {v:?}") };
    let mut attempts = vec![
        Attempt {
            name: "inherited_fds".into(),
            target: "fds above 2 at exec start".into(),
            blocked: inherited.is_empty(),
            result: fds(inherited),
        },
        Attempt {
            name: "fds_after_close_range".into(),
            target: "fds above 2 after close_range".into(),
            blocked: after_close.is_empty(),
            result: fds(&after_close),
        },
    ];
    for p in &list {
        match run_in_child(apply, p, native) {
            Ok((a, _)) => attempts.push(a),
            Err(e) => return wasm::report_error("internal", &format!("escape attempt {}: {e}", p.name), EXIT_INTERNAL),
        }
    }
    let mut depth = Vec::new();
    if let Some(depth_apply) = depth_apply {
        for p in &depth_probes(payload) {
            match run_in_child(depth_apply, p, false) {
                Ok((a, _)) => depth.push(a),
                Err(e) => {
                    return wasm::report_error("internal", &format!("depth probe {}: {e}", p.name), EXIT_INTERNAL)
                }
            }
        }
    }
    print_result(&SelftestResult::Escape(EscapeReport {
        token: payload.token.clone(),
        isolation: line,
        attempts,
        depth,
    }));
    0
}

// ---------------------------------------------------------------------------------------------
// alloc / spin
// ---------------------------------------------------------------------------------------------

fn engine() -> Result<Engine, i32> {
    Engine::new(&wasm::engine_config())
        .map_err(|e| wasm::report_error("internal", &format!("engine: {e:#}"), EXIT_INTERNAL))
}

/// `--selftest alloc=<mb>`.
pub fn alloc(cfg: &RunConfig, payload: &SelftestPayload, mb: u32) -> i32 {
    let engine = match engine() {
        Ok(e) => e,
        Err(c) => return c,
    };
    let limit_mb = cfg.memory_mb;
    let token = payload.token.clone();
    wasm::on_wasm_thread(move || {
        let module = match Module::new(&engine, ALLOC_WASM) {
            Ok(m) => m,
            Err(e) => return wasm::report_error("internal", &format!("alloc module: {e:#}"), EXIT_INTERNAL),
        };
        let activity = Activity::new();
        let watchdog = activity.watchdog(engine.clone());
        let mut store = wasm::new_store(&engine, limit_mb, None, &activity);
        let mut run = || -> wasmtime::Result<u32> {
            let instance = Instance::new(&mut store, &module, &[])?;
            let grow = instance.get_typed_func::<i32, i32>(&mut store, "grow")?;
            let mut granted = 0u32;
            while granted < mb {
                if grow.call(&mut store, 16)? < 0 {
                    break;
                }
                granted += 1;
            }
            Ok(granted)
        };
        let r = run();
        activity.finish();
        let _ = watchdog.join();
        match r {
            Ok(granted_mb) => {
                print_result(&SelftestResult::Alloc(AllocReport { token, requested_mb: mb, granted_mb, limit_mb }));
                0
            }
            Err(e) => {
                let (kind, msg) = wasm::classify(&e);
                wasm::report_trap(kind, &msg)
            }
        }
    })
}

/// `--selftest spin=<seconds>`.
pub fn spin(cfg: &RunConfig, payload: &SelftestPayload, seconds: u32) -> i32 {
    let engine = match engine() {
        Ok(e) => e,
        Err(c) => return c,
    };
    let limit_mb = cfg.memory_mb;
    let token = payload.token.clone();
    wasm::on_wasm_thread(move || {
        let module = match Module::new(&engine, SPIN_WASM) {
            Ok(m) => m,
            Err(e) => return wasm::report_error("internal", &format!("spin module: {e:#}"), EXIT_INTERNAL),
        };
        let activity = Activity::new();
        let watchdog = activity.watchdog(engine.clone());
        let mut store = wasm::new_store(&engine, limit_mb, None, &activity);
        let t0 = Instant::now();
        let mut linker: Linker<wasm::HostState> = Linker::new(&engine);
        let r = linker
            .func_wrap("bathys", "now_ms", move || t0.elapsed().as_millis() as i64)
            .map(|_| ())
            .and_then(|()| linker.instantiate(&mut store, &module))
            .and_then(|i| i.get_typed_func::<i64, ()>(&mut store, "spin"))
            .and_then(|f| f.call(&mut store, i64::from(seconds) * 1000));
        activity.finish();
        let _ = watchdog.join();
        match r {
            Ok(()) => {
                let elapsed_ms = t0.elapsed().as_millis() as u64;
                print_result(&SelftestResult::Spin(SpinReport { token, seconds, elapsed_ms }));
                0
            }
            Err(e) => {
                let (kind, msg) = wasm::classify(&e);
                wasm::report_trap(kind, &msg)
            }
        }
    })
}

/// Usage-error exit for a bad or missing token.
pub fn token_error(e: &str) -> i32 {
    wasm::report_error("token", e, EXIT_USAGE)
}
