// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! Run a provider with its writes to the fake sysfs tree routed through the suite's kernel
//! model, without root, without FUSE and without touching the provider's code.
//!
//! The provider is started with a seccomp filter (installed between fork and exec, with
//! `PR_SET_NO_NEW_PRIVS`, both unprivileged) that turns `write`, `pwrite64`, `writev`,
//! `pwritev`, `pwritev2` (on any descriptor: a redirected stdout can be a sysfs file), opens
//! for writing (`openat`, `open`, `creat`
//! with a write, create or truncate flag) and every `openat2` into user notifications
//! (`SECCOMP_RET_USER_NOTIF`, Linux 5.0; `SECCOMP_USER_NOTIF_FLAG_CONTINUE` 5.5,
//! `SECCOMP_ADDFD_FLAG_SEND` 5.14). A supervisor thread in the suite receives each one:
//!
//! - a write to a file under the fake root: the supervisor reads the buffer from the
//!   provider's memory (`process_vm_readv`, allowed for its own child), hands path and bytes
//!   to the [`Kernel`] (which applies the kernel's store semantics to the backing file or
//!   returns an errno), and answers with the byte count or the errno, exactly as the kernel
//!   would have;
//! - an open for writing under the fake root: the [`Kernel`] decides (EACCES for attributes
//!   the provider's package never grants, which are recorded as violations; a truncating
//!   open of an attribute is re-done without `O_TRUNC`, as sysfs ignores it, and the new
//!   descriptor is injected with `SECCOMP_IOCTL_NOTIF_ADDFD`);
//! - anything else (stderr, sockets, files outside the root): the call continues unchanged.
//!
//! The provider's reads are not intercepted: the backing files hold what the kernel would
//! show. In [`Mode::Observe`] (a provider that emulates the kernel itself in a test build)
//! every call continues and is only recorded.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

use crate::kernel::{Kernel, OpenDecision};

// ---- seccomp ABI (include/uapi/linux/seccomp.h, filter.h) ------------------------------

#[repr(C)]
#[derive(Clone, Copy)]
struct SockFilter {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

#[repr(C)]
struct SockFprog {
    len: u16,
    filter: *const SockFilter,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct SeccompData {
    nr: i32,
    arch: u32,
    instruction_pointer: u64,
    args: [u64; 6],
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct SeccompNotif {
    id: u64,
    pid: u32,
    flags: u32,
    data: SeccompData,
}

#[repr(C)]
#[derive(Default)]
struct SeccompNotifResp {
    id: u64,
    val: i64,
    error: i32,
    flags: u32,
}

#[repr(C)]
#[derive(Default)]
struct SeccompNotifAddfd {
    id: u64,
    flags: u32,
    srcfd: u32,
    newfd: u32,
    newfd_flags: u32,
}

const SECCOMP_SET_MODE_FILTER: libc::c_ulong = 1;
const SECCOMP_FILTER_FLAG_NEW_LISTENER: libc::c_ulong = 1 << 3;
const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
const SECCOMP_RET_USER_NOTIF: u32 = 0x7fc0_0000;
const SECCOMP_USER_NOTIF_FLAG_CONTINUE: u32 = 1;
const SECCOMP_ADDFD_FLAG_SEND: u32 = 1 << 1;
const fn iowr(nr: u32, size: u32) -> libc::c_ulong {
    ((3u32 << 30) | (size << 16) | ((b'!' as u32) << 8) | nr) as libc::c_ulong
}
const fn iow(nr: u32, size: u32) -> libc::c_ulong {
    ((1u32 << 30) | (size << 16) | ((b'!' as u32) << 8) | nr) as libc::c_ulong
}
const NOTIF_RECV: libc::c_ulong = iowr(0, std::mem::size_of::<SeccompNotif>() as u32);
const NOTIF_SEND: libc::c_ulong = iowr(1, std::mem::size_of::<SeccompNotifResp>() as u32);
const NOTIF_ID_VALID: libc::c_ulong = iow(2, 8);
const NOTIF_ADDFD: libc::c_ulong = iow(3, std::mem::size_of::<SeccompNotifAddfd>() as u32);

const BPF_LD_W_ABS: u16 = 0x20;
const BPF_JEQ_K: u16 = 0x15;
const BPF_JSET_K: u16 = 0x45;
const BPF_RET_K: u16 = 0x06;

#[cfg(target_arch = "x86_64")]
const AUDIT_ARCH: u32 = 0xC000_003E;
#[cfg(target_arch = "aarch64")]
const AUDIT_ARCH: u32 = 0xC000_00B7;

/// Flags that make an open a write: access mode, create, truncate.
const WRITE_FLAGS: u32 = (libc::O_WRONLY | libc::O_RDWR | libc::O_CREAT | libc::O_TRUNC) as u32;

/// What the supervisor does with the provider's writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Mode {
    /// The suite's kernel model applies every write under the root.
    Kernel,
    /// The provider emulates the kernel itself: record writes, refuse never-granted
    /// attributes, let everything else continue.
    Observe,
}

enum Jump {
    To(&'static str),
    Next,
}

enum Insn {
    Ld(u32),
    JeqTo(u32, Jump, Jump),
    JsetTo(u32, Jump, Jump),
    Ret(u32),
    Label(&'static str),
}

fn assemble(prog: &[Insn]) -> Vec<SockFilter> {
    let mut labels = std::collections::HashMap::new();
    let mut pc = 0usize;
    for i in prog {
        match i {
            Insn::Label(l) => {
                labels.insert(*l, pc);
            }
            _ => pc += 1,
        }
    }
    let mut out = Vec::new();
    for i in prog {
        let pc = out.len();
        let off = |j: &Jump| -> u8 {
            match j {
                Jump::Next => 0,
                Jump::To(l) => u8::try_from(labels[l] - pc - 1).expect("short jump"),
            }
        };
        match i {
            Insn::Label(_) => {}
            Insn::Ld(o) => out.push(SockFilter {
                code: BPF_LD_W_ABS,
                jt: 0,
                jf: 0,
                k: *o,
            }),
            Insn::Ret(v) => out.push(SockFilter {
                code: BPF_RET_K,
                jt: 0,
                jf: 0,
                k: *v,
            }),
            Insn::JeqTo(k, t, f) => out.push(SockFilter {
                code: BPF_JEQ_K,
                jt: off(t),
                jf: off(f),
                k: *k,
            }),
            Insn::JsetTo(k, t, f) => out.push(SockFilter {
                code: BPF_JSET_K,
                jt: off(t),
                jf: off(f),
                k: *k,
            }),
        }
    }
    out
}

/// The filter; with `trap_reads` every open is a notification (slow EC reads).
fn filter(trap_reads: bool) -> Vec<SockFilter> {
    use Insn::*;
    use Jump::*;
    let arg = |n: u32| 16 + 8 * n; // low 32 bits of args[n] (little endian)
    let nr = |n: libc::c_long| n as u32;
    let mut p = vec![
        Ld(4),
        JeqTo(AUDIT_ARCH, Next, To("allow")),
        Ld(0),
        JeqTo(nr(libc::SYS_write), To("notify"), Next),
        JeqTo(nr(libc::SYS_pwrite64), To("notify"), Next),
        JeqTo(nr(libc::SYS_writev), To("notify"), Next),
        JeqTo(nr(libc::SYS_pwritev), To("notify"), Next),
        JeqTo(nr(libc::SYS_pwritev2), To("notify"), Next),
        JeqTo(
            nr(libc::SYS_openat),
            if trap_reads {
                To("notify")
            } else {
                To("flags2")
            },
            Next,
        ),
        JeqTo(nr(libc::SYS_openat2), To("notify"), Next),
    ];
    #[cfg(target_arch = "x86_64")]
    p.extend([
        JeqTo(
            nr(libc::SYS_open),
            if trap_reads {
                To("notify")
            } else {
                To("flags1")
            },
            Next,
        ),
        JeqTo(nr(libc::SYS_creat), To("notify"), Next),
    ]);
    p.extend([
        Ret(SECCOMP_RET_ALLOW),
        Label("flags2"),
        Ld(arg(2)),
        JsetTo(WRITE_FLAGS, To("notify"), To("allow")),
        Label("flags1"),
        Ld(arg(1)),
        JsetTo(WRITE_FLAGS, To("notify"), To("allow")),
        Label("notify"),
        Ret(SECCOMP_RET_USER_NOTIF),
        Label("allow"),
        Ret(SECCOMP_RET_ALLOW),
    ]);
    assemble(&p)
}

/// A provider process under supervision; the supervisor thread ends when the process does.
pub struct Supervised {
    /// The provider process.
    pub child: Child,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Supervised {
    /// The provider's pid.
    pub fn pid(&self) -> u32 {
        self.child.id()
    }
}

impl Drop for Supervised {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn send_fd(sock: RawFd, fd: RawFd) -> io::Result<()> {
    // Async-signal-safe: stack buffers and one sendmsg(2).
    let mut byte = [0u8; 1];
    let mut iov = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let mut cbuf = [0u8; 64];
    // SAFETY: msghdr is plain data; CMSG_* only compute offsets inside cbuf, which is large
    // enough for one descriptor.
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cbuf.as_mut_ptr().cast();
        msg.msg_controllen = libc::CMSG_SPACE(std::mem::size_of::<RawFd>() as u32) as _;
        let c = libc::CMSG_FIRSTHDR(&msg);
        (*c).cmsg_level = libc::SOL_SOCKET;
        (*c).cmsg_type = libc::SCM_RIGHTS;
        (*c).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<RawFd>() as u32) as _;
        std::ptr::copy_nonoverlapping(
            (&fd as *const RawFd).cast::<u8>(),
            libc::CMSG_DATA(c),
            std::mem::size_of::<RawFd>(),
        );
        if libc::sendmsg(sock, &msg, 0) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn recv_fd(sock: RawFd) -> io::Result<OwnedFd> {
    let mut byte = [0u8; 1];
    let mut iov = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let mut cbuf = [0u8; 64];
    // SAFETY: as in send_fd; the received descriptor is checked before use.
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cbuf.as_mut_ptr().cast();
        msg.msg_controllen = cbuf.len() as _;
        if libc::recvmsg(sock, &mut msg, libc::MSG_CMSG_CLOEXEC) <= 0 {
            return Err(io::Error::last_os_error());
        }
        let c = libc::CMSG_FIRSTHDR(&msg);
        if c.is_null() || (*c).cmsg_type != libc::SCM_RIGHTS {
            return Err(io::Error::other("no descriptor received"));
        }
        let mut fd: RawFd = -1;
        std::ptr::copy_nonoverlapping(
            libc::CMSG_DATA(c),
            (&mut fd as *mut RawFd).cast::<u8>(),
            std::mem::size_of::<RawFd>(),
        );
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

/// Start `cmd` under supervision, with `kernel` applying writes under its root.
pub fn spawn(mut cmd: Command, kernel: Arc<Kernel>, mode: Mode) -> io::Result<Supervised> {
    let mut pair = [0 as RawFd; 2];
    // SAFETY: socketpair fills two descriptors we then own.
    if unsafe {
        libc::socketpair(
            libc::AF_UNIX,
            libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
            0,
            pair.as_mut_ptr(),
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fresh descriptors from socketpair.
    let (ours, theirs) = unsafe { (OwnedFd::from_raw_fd(pair[0]), OwnedFd::from_raw_fd(pair[1])) };
    let prog: &'static [SockFilter] = Box::leak(filter(kernel.traps_reads()).into_boxed_slice());
    let fprog: &'static SockFprog = Box::leak(Box::new(SockFprog {
        len: prog.len() as u16,
        filter: prog.as_ptr(),
    }));
    let fprog_addr = fprog as *const SockFprog as usize;
    let their_fd = theirs.as_raw_fd();
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let root = kernel.root().to_path_buf();
    // The supervisor must be ready before the child's first trapped call (even exec failure
    // reporting writes to a pipe).
    let thread = std::thread::Builder::new()
        .name("hwc-supervisor".into())
        .spawn(move || {
            let Ok(listener) = recv_fd(ours.as_raw_fd()) else {
                return;
            };
            serve(listener, &root, &kernel, mode, &stop2);
        })?;
    // SAFETY: the closure only makes async-signal-safe system calls (prctl, seccomp,
    // sendmsg, close) on data prepared before fork.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            let fd = libc::syscall(
                libc::SYS_seccomp,
                SECCOMP_SET_MODE_FILTER,
                SECCOMP_FILTER_FLAG_NEW_LISTENER,
                fprog_addr as *const SockFprog,
            );
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            send_fd(their_fd, fd as RawFd)?;
            libc::close(fd as RawFd);
            Ok(())
        });
    }
    let child = cmd.spawn();
    drop(theirs);
    match child {
        Ok(child) => Ok(Supervised {
            child,
            stop,
            thread: Some(thread),
        }),
        Err(e) => {
            stop.store(true, Ordering::SeqCst);
            let _ = thread.join();
            Err(e)
        }
    }
}

fn respond(listener: RawFd, id: u64, result: Result<i64, i32>) {
    let mut resp = SeccompNotifResp {
        id,
        ..Default::default()
    };
    match result {
        Ok(v) => resp.val = v,
        Err(e) => resp.error = -e,
    }
    // SAFETY: valid listener and response struct; errors (the task died) are ignored.
    unsafe {
        libc::ioctl(listener, NOTIF_SEND, &mut resp);
    }
}

fn continue_call(listener: RawFd, id: u64) {
    let mut resp = SeccompNotifResp {
        id,
        flags: SECCOMP_USER_NOTIF_FLAG_CONTINUE,
        ..Default::default()
    };
    // SAFETY: as in respond.
    unsafe {
        libc::ioctl(listener, NOTIF_SEND, &mut resp);
    }
}

fn still_valid(listener: RawFd, id: u64) -> bool {
    let mut id = id;
    // SAFETY: valid listener; the kernel reads one u64.
    unsafe { libc::ioctl(listener, NOTIF_ID_VALID, &mut id) == 0 }
}

/// Read `len` bytes at `addr` of process `pid`.
fn read_mem(pid: u32, addr: u64, len: usize) -> io::Result<Vec<u8>> {
    let mut buf = vec![0u8; len];
    if len == 0 {
        return Ok(buf);
    }
    let local = libc::iovec {
        iov_base: buf.as_mut_ptr().cast(),
        iov_len: len,
    };
    let remote = libc::iovec {
        iov_base: addr as *mut libc::c_void,
        iov_len: len,
    };
    // SAFETY: the local buffer is ours and len bytes long; the kernel checks the remote one.
    let n = unsafe { libc::process_vm_readv(pid as libc::pid_t, &local, 1, &remote, 1, 0) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    buf.truncate(n as usize);
    Ok(buf)
}

/// A NUL-terminated string at `addr` of `pid` (at most PATH_MAX), read page by page.
fn read_cstr(pid: u32, addr: u64) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut a = addr;
    while out.len() < 4096 {
        let to_page = 4096 - (a as usize % 4096);
        let chunk = read_mem(pid, a, to_page.min(4096 - out.len()))?;
        if chunk.is_empty() {
            break;
        }
        if let Some(i) = chunk.iter().position(|b| *b == 0) {
            out.extend_from_slice(&chunk[..i]);
            return Ok(out);
        }
        a += chunk.len() as u64;
        out.extend_from_slice(&chunk);
    }
    Err(io::Error::from_raw_os_error(libc::ENAMETOOLONG))
}

fn link(path: &str) -> Option<PathBuf> {
    std::fs::read_link(path).ok()
}

/// Lexically normalize an absolute path (no symlink resolution).
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::from("/");
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(n) => out.push(n),
            _ => {}
        }
    }
    out
}

/// Where `path` (relative to `dirfd` of `pid`) resolves, following symlinks except the last
/// component when `nofollow`.
fn resolve(pid: u32, dirfd: i32, path: &[u8], nofollow: bool) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let p = Path::new(std::ffi::OsStr::from_bytes(path));
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        let base = if dirfd == libc::AT_FDCWD {
            link(&format!("/proc/{pid}/cwd"))?
        } else {
            link(&format!("/proc/{pid}/fd/{dirfd}"))?
        };
        base.join(p)
    };
    let abs = normalize(&abs);
    let parent = abs.parent()?.canonicalize().ok()?;
    let joined = parent.join(abs.file_name()?);
    if nofollow {
        Some(joined)
    } else {
        Some(joined.canonicalize().unwrap_or(joined))
    }
}

fn serve(listener: OwnedFd, root: &Path, kernel: &Kernel, mode: Mode, stop: &AtomicBool) {
    let lfd = listener.as_raw_fd();
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    loop {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let mut pfd = libc::pollfd {
            fd: lfd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        let r = unsafe { libc::poll(&mut pfd, 1, 200) };
        if r < 0 {
            if io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return;
        }
        if r == 0 {
            continue;
        }
        if pfd.revents & libc::POLLHUP != 0 && pfd.revents & libc::POLLIN == 0 {
            return; // every filtered task has exited
        }
        let mut n = SeccompNotif::default();
        // SAFETY: valid listener and a zeroed notification struct.
        if unsafe { libc::ioctl(lfd, NOTIF_RECV, &mut n) } < 0 {
            continue; // ENOENT: the task died before we read it
        }
        handle(lfd, &n, &root, kernel, mode);
    }
}

fn handle(lfd: RawFd, n: &SeccompNotif, root: &Path, kernel: &Kernel, mode: Mode) {
    let nr = libc::c_long::from(n.data.nr);
    let a = n.data.args;
    let pid = n.pid;
    let is_write = [
        libc::SYS_write,
        libc::SYS_pwrite64,
        libc::SYS_writev,
        libc::SYS_pwritev,
        libc::SYS_pwritev2,
    ]
    .contains(&nr);
    if is_write {
        let fd = a[0] as i32;
        let Some(path) = link(&format!("/proc/{pid}/fd/{fd}")) else {
            return continue_call(lfd, n.id);
        };
        let Ok(rel) = path.strip_prefix(root) else {
            return continue_call(lfd, n.id);
        };
        let data = if nr == libc::SYS_write || nr == libc::SYS_pwrite64 {
            read_mem(pid, a[1], (a[2] as usize).min(65536))
        } else {
            // iovec array
            let cnt = (a[2] as usize).min(64);
            read_mem(pid, a[1], cnt * 16).and_then(|raw| {
                let mut out = Vec::new();
                for i in 0..raw.len() / 16 {
                    let base =
                        u64::from_ne_bytes(raw[i * 16..i * 16 + 8].try_into().unwrap_or_default());
                    let len = u64::from_ne_bytes(
                        raw[i * 16 + 8..i * 16 + 16].try_into().unwrap_or_default(),
                    );
                    out.extend(read_mem(pid, base, (len as usize).min(65536))?);
                }
                Ok(out)
            })
        };
        let Ok(data) = data else {
            return continue_call(lfd, n.id);
        };
        if !still_valid(lfd, n.id) {
            return;
        }
        let rel = rel.to_path_buf();
        match mode {
            Mode::Observe => {
                kernel.observe_write(&rel, &data);
                continue_call(lfd, n.id)
            }
            Mode::Kernel => match kernel.provider_write(&rel, &data) {
                Some(Ok(())) => respond(lfd, n.id, Ok(data.len() as i64)),
                Some(Err(errno)) => respond(lfd, n.id, Err(errno)),
                None => continue_call(lfd, n.id),
            },
        }
        return;
    }
    // An open: openat(dirfd, path, flags), openat2(dirfd, path, how), open(path, flags), creat(path).
    let (dirfd, path_ptr, flags) = match nr {
        x if x == libc::SYS_openat => (a[0] as i32, a[1], a[2] as i32),
        x if x == libc::SYS_openat2 => {
            let how = read_mem(pid, a[2], 8).ok();
            let f = how
                .and_then(|b| b.try_into().ok())
                .map(u64::from_ne_bytes)
                .unwrap_or(0);
            (a[0] as i32, a[1], f as i32)
        }
        #[cfg(target_arch = "x86_64")]
        x if x == libc::SYS_open => (libc::AT_FDCWD, a[0], a[1] as i32),
        #[cfg(target_arch = "x86_64")]
        x if x == libc::SYS_creat => (
            libc::AT_FDCWD,
            a[0],
            libc::O_CREAT | libc::O_WRONLY | libc::O_TRUNC,
        ),
        _ => return continue_call(lfd, n.id),
    };
    let Ok(raw) = read_cstr(pid, path_ptr) else {
        return continue_call(lfd, n.id);
    };
    let nofollow = flags & libc::O_NOFOLLOW != 0;
    let Some(abs) = resolve(pid, dirfd, &raw, nofollow) else {
        return continue_call(lfd, n.id);
    };
    let Ok(rel) = abs.strip_prefix(root) else {
        return continue_call(lfd, n.id);
    };
    if flags & WRITE_FLAGS as i32 == 0 {
        // a read: an embedded-controller attribute takes as long as an EC transaction (one
        // at a time, as the kernel's EC lock serializes them)
        if let Some(d) = kernel.read_delay(rel) {
            std::thread::sleep(d);
        }
        return continue_call(lfd, n.id);
    }
    if !still_valid(lfd, n.id) {
        return;
    }
    match kernel.provider_open(rel, flags, mode) {
        OpenDecision::Continue => continue_call(lfd, n.id),
        OpenDecision::Errno(e) => respond(lfd, n.id, Err(e)),
        OpenDecision::ReopenWithoutTruncate => {
            let Ok(c) = CString::new(abs.as_os_str().as_encoded_bytes()) else {
                return respond(lfd, n.id, Err(libc::EINVAL));
            };
            let own_flags =
                (flags & !(libc::O_TRUNC | libc::O_CREAT | libc::O_EXCL)) | libc::O_CLOEXEC;
            // SAFETY: a valid C string; the descriptor is closed below after injection.
            let fd = unsafe { libc::open(c.as_ptr(), own_flags) };
            if fd < 0 {
                let e = io::Error::last_os_error()
                    .raw_os_error()
                    .unwrap_or(libc::EIO);
                return respond(lfd, n.id, Err(e));
            }
            let mut add = SeccompNotifAddfd {
                id: n.id,
                flags: SECCOMP_ADDFD_FLAG_SEND,
                srcfd: fd as u32,
                newfd: 0,
                newfd_flags: if flags & libc::O_CLOEXEC != 0 {
                    libc::O_CLOEXEC as u32
                } else {
                    0
                },
            };
            // SAFETY: valid listener and addfd struct; on success the kernel answers the call.
            let r = unsafe { libc::ioctl(lfd, NOTIF_ADDFD, &mut add) };
            // SAFETY: our own descriptor from open above.
            unsafe { libc::close(fd) };
            if r < 0 {
                // Kernels without SECCOMP_ADDFD_FLAG_SEND: let the open (and its O_TRUNC) run;
                // the kernel model restores the content on the following write.
                continue_call(lfd, n.id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_assembles_with_short_jumps() {
        let f = filter(false);
        assert!(f.len() < 40);
        assert_eq!(filter(true).len(), f.len());
        assert_eq!(f.last().unwrap().k, SECCOMP_RET_ALLOW);
        assert_eq!(std::mem::size_of::<SeccompNotif>(), 80);
        assert_eq!(std::mem::size_of::<SeccompNotifResp>(), 24);
        assert_eq!(std::mem::size_of::<SeccompNotifAddfd>(), 24);
        assert_eq!(NOTIF_RECV, 0xC050_2100);
        assert_eq!(NOTIF_SEND, 0xC018_2101);
        assert_eq!(NOTIF_ID_VALID, 0x4008_2102);
        assert_eq!(NOTIF_ADDFD, 0x4018_2103);
    }

    #[test]
    fn normalize_paths() {
        assert_eq!(
            normalize(Path::new("/a/b/../c/./d")),
            PathBuf::from("/a/c/d")
        );
        assert_eq!(normalize(Path::new("/../x")), PathBuf::from("/x"));
    }
}
