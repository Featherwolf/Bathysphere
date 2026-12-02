// SPDX-License-Identifier: GPL-2.0-or-later
//! The seccomp allowlist (SPEC §5.1).
//!
//! Every syscall not listed here kills the whole process (`SECCOMP_RET_KILL_PROCESS`, the parent
//! sees `SIGSYS`). The list is what the exec measurably needs after isolation is applied, taken
//! with `strace -f` over the integration tests (plugin round trip, traps, out-of-memory, the
//! selftests, precompiled and compiled modules, glibc and static musl builds; see the README and
//! `tools/seccomp-measure.py`), plus a few documented fallbacks. A consequence: `abort()` (a Rust
//! double panic) cannot raise `SIGABRT` (`tgkill`/`tkill` are not allowed) and shows as `SIGSYS`.
//! Notably absent: `socket`, `socketpair`, `connect`, `bind`, `ptrace`,
//! `process_vm_readv/writev`, `mount`, `umount2`, `pivot_root`, `chroot`, `unshare`, `setns`,
//! `bpf`, `perf_event_open`, `keyctl`, `add_key`, `request_key`, `userfaultfd`, `execve`,
//! `execveat`, `fork`/`vfork`, `kill`, `tkill`, `io_uring_*`, `memfd_secret`, `open_by_handle_at`,
//! module and reboot calls.
//!
//! Two filters are installed. The allowlist (kill on mismatch) and a second one that answers
//! `clone3` with `ENOSYS` (glibc tries `clone3` first and falls back to `clone`, whose flags a
//! filter can inspect: only `CLONE_THREAD` clones are allowed, so no new processes).

use std::collections::BTreeMap;

use seccompiler::{
    apply_filter_all_threads, BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition,
    SeccompFilter, SeccompRule, TargetArch,
};

/// One allowlist entry.
pub struct Allowed {
    /// Syscall name (for docs and tests).
    pub name: &'static str,
    /// Syscall number on this architecture.
    pub nr: i64,
    /// Argument conditions (any rule matches); empty = unconditional.
    pub rules: fn() -> Vec<SeccompRule>,
    /// Why it is needed.
    pub why: &'static str,
}

fn any() -> Vec<SeccompRule> {
    Vec::new()
}

fn cond(arg: u8, op: SeccompCmpOp, v: u64) -> SeccompCondition {
    SeccompCondition::new(arg, SeccompCmpArgLen::Qword, op, v).expect("valid condition")
}

fn rule(c: Vec<SeccompCondition>) -> SeccompRule {
    SeccompRule::new(c).expect("valid rule")
}

/// Namespace flags `clone` must not carry (§5.1). `CLONE_NEWTIME` shares its bit with the exit
/// signal in `clone(2)` and can only be requested through `clone3`, which is refused anyway.
pub const CLONE_NAMESPACE_FLAGS: u64 = (libc::CLONE_NEWNS
    | libc::CLONE_NEWCGROUP
    | libc::CLONE_NEWUTS
    | libc::CLONE_NEWIPC
    | libc::CLONE_NEWUSER
    | libc::CLONE_NEWPID
    | libc::CLONE_NEWNET) as u64;

/// `clone` only for threads: the flags contain `CLONE_THREAD` and no namespace flag.
fn clone_thread() -> Vec<SeccompRule> {
    let t = libc::CLONE_THREAD as u64;
    vec![rule(vec![cond(0, SeccompCmpOp::MaskedEq(t), t), cond(0, SeccompCmpOp::MaskedEq(CLONE_NAMESPACE_FLAGS), 0)])]
}

/// `fcntl` commands the exec and its libraries use: descriptor and status flags, close-on-exec
/// duplication, and sealing (wasmtime seals the memfd that holds a module's copy-on-write memory
/// image; measured with a module compiled in the sandbox). Notably not `F_SETOWN`/`F_SETOWN_EX`/
/// `F_SETSIG` (with `O_ASYNC` they make the kernel send a chosen signal, even `SIGKILL`, to any
/// process the caller may signal: under NoBwrap with a Landlock ABI below 6 that is every process
/// of the user), `F_SETLEASE` and `F_NOTIFY` (signals too) or the lock commands.
pub const FCNTL_ALLOWED: [libc::c_int; 8] = [
    libc::F_DUPFD,
    libc::F_DUPFD_CLOEXEC,
    libc::F_GETFD,
    libc::F_SETFD,
    libc::F_GETFL,
    libc::F_SETFL,
    1033, // F_ADD_SEALS
    1034, // F_GET_SEALS
];

fn fcntl_flags_only() -> Vec<SeccompRule> {
    FCNTL_ALLOWED.into_iter().map(|cmd| rule(vec![cond(1, SeccompCmpOp::Eq, cmd as u64)])).collect()
}

/// `prctl` only for `PR_SET_NAME`.
fn prctl_set_name() -> Vec<SeccompRule> {
    vec![rule(vec![cond(0, SeccompCmpOp::Eq, libc::PR_SET_NAME as u64)])]
}

/// `ioctl` only for the two isatty probes: `TCGETS` (glibc) and `TIOCGWINSZ` (musl).
fn ioctl_isatty() -> Vec<SeccompRule> {
    // The request constants are `c_ulong`, which is not `u64` on every target.
    #[allow(clippy::unnecessary_cast)]
    let requests = [libc::TCGETS as u64, libc::TIOCGWINSZ as u64];
    requests.into_iter().map(|req| rule(vec![cond(1, SeccompCmpOp::Eq, req)])).collect()
}

macro_rules! allow {
    ($name:ident, $rules:expr, $why:expr) => {
        Allowed { name: stringify!($name), nr: paste_sys!($name), rules: $rules, why: $why }
    };
}

macro_rules! paste_sys {
    (read) => {
        libc::SYS_read
    };
    (write) => {
        libc::SYS_write
    };
    (pread64) => {
        libc::SYS_pread64
    };
    (close) => {
        libc::SYS_close
    };
    (fstat) => {
        libc::SYS_fstat
    };
    (statx) => {
        libc::SYS_statx
    };
    (openat) => {
        libc::SYS_openat
    };
    (openat2) => {
        libc::SYS_openat2
    };
    (fcntl) => {
        libc::SYS_fcntl
    };
    (ioctl) => {
        libc::SYS_ioctl
    };
    (mmap) => {
        libc::SYS_mmap
    };
    (munmap) => {
        libc::SYS_munmap
    };
    (mprotect) => {
        libc::SYS_mprotect
    };
    (mremap) => {
        libc::SYS_mremap
    };
    (madvise) => {
        libc::SYS_madvise
    };
    (brk) => {
        libc::SYS_brk
    };
    (memfd_create) => {
        libc::SYS_memfd_create
    };
    (futex) => {
        libc::SYS_futex
    };
    (clone) => {
        libc::SYS_clone
    };
    (clone3) => {
        libc::SYS_clone3
    };
    (set_robust_list) => {
        libc::SYS_set_robust_list
    };
    (rseq) => {
        libc::SYS_rseq
    };
    (sched_getaffinity) => {
        libc::SYS_sched_getaffinity
    };
    (rt_sigaction) => {
        libc::SYS_rt_sigaction
    };
    (rt_sigprocmask) => {
        libc::SYS_rt_sigprocmask
    };
    (rt_sigreturn) => {
        libc::SYS_rt_sigreturn
    };
    (sigaltstack) => {
        libc::SYS_sigaltstack
    };
    (gettid) => {
        libc::SYS_gettid
    };
    (getuid) => {
        libc::SYS_getuid
    };
    (prctl) => {
        libc::SYS_prctl
    };
    (getrandom) => {
        libc::SYS_getrandom
    };
    (clock_nanosleep) => {
        libc::SYS_clock_nanosleep
    };
    (exit) => {
        libc::SYS_exit
    };
    (exit_group) => {
        libc::SYS_exit_group
    };
    (clock_gettime) => {
        libc::SYS_clock_gettime
    };
    (clock_getres) => {
        libc::SYS_clock_getres
    };
    (gettimeofday) => {
        libc::SYS_gettimeofday
    };
    (restart_syscall) => {
        libc::SYS_restart_syscall
    };
    (ppoll) => {
        libc::SYS_ppoll
    };
    (open) => {
        libc::SYS_open
    };
    (poll) => {
        libc::SYS_poll
    };
}

/// The allowlist. "measured" entries were seen after the filter was installed in the strace runs
/// of the integration tests (glibc and musl builds, README); the others are justified fallbacks.
pub fn allowlist() -> Vec<Allowed> {
    #[allow(unused_mut)]
    let mut v = vec![
        allow!(read, any, "measured: stdin, module and package files"),
        allow!(write, any, "measured: stdout/stderr (protocol lines, BATHYS-* lines)"),
        allow!(pread64, any, "measured: WASI fd_read of package files (cap-std)"),
        allow!(close, any, "measured: closing package files"),
        allow!(fstat, any, "measured (musl): file metadata of open files"),
        allow!(statx, any, "measured (glibc): file metadata of open files"),
        allow!(openat, any, "measured: opening module and package files (Landlock: read-only /app and /plugin)"),
        allow!(openat2, any, "measured: cap-std's RESOLVE_BENEATH opens under the /plugin preopen"),
        allow!(fcntl, fcntl_flags_only, "measured: F_GETFD/F_GETFL on open files; descriptor/status flags only"),
        allow!(ioctl, ioctl_isatty, "measured: isatty on stdio (glibc TCGETS, musl TIOCGWINSZ) only"),
        allow!(mmap, any, "measured: linear memory, compiled code, the .cwasm image, thread stacks"),
        allow!(munmap, any, "measured: freeing memory"),
        allow!(mprotect, any, "measured: making code executable, growing linear memory, guard pages"),
        allow!(mremap, any, "measured: allocator"),
        allow!(madvise, any, "measured (glibc): allocator"),
        allow!(brk, any, "measured: allocator"),
        allow!(memfd_create, any, "measured: wasmtime's copy-on-write image of a compiled module's data"),
        allow!(futex, any, "measured: locks, condition variables, thread joins"),
        allow!(clone, clone_thread, "measured: threads only (CLONE_THREAD, no namespace flags): wasm thread, watchdog"),
        allow!(clone3, any, "measured (glibc): answered ENOSYS by the second filter, glibc falls back to clone"),
        allow!(set_robust_list, any, "measured (glibc): thread start"),
        allow!(rseq, any, "measured (glibc): thread start"),
        allow!(sched_getaffinity, any, "measured: thread start (Rust std)"),
        allow!(rt_sigaction, any, "measured: wasmtime's trap handlers"),
        allow!(rt_sigprocmask, any, "measured: thread start, trap handling"),
        allow!(rt_sigreturn, any, "measured: returning from wasmtime's trap handler"),
        allow!(sigaltstack, any, "measured: wasmtime's per-thread signal stack"),
        allow!(gettid, any, "measured: thread start"),
        allow!(getuid, any, "measured: owner check of the .cwasm"),
        allow!(prctl, prctl_set_name, "measured: PR_SET_NAME (thread names) only"),
        allow!(getrandom, any, "measured: WASI random_get, hash seeds"),
        allow!(clock_nanosleep, any, "measured: the watchdog's 10 ms tick"),
        allow!(exit, any, "measured: thread exit"),
        allow!(exit_group, any, "measured: process exit"),
        allow!(
            clock_gettime,
            any,
            "the watchdog reads the wasm thread's CPU-time clock (the vDSO does not serve it); fallback for \
             WASI clocks when the vDSO cannot serve the clocksource"
        ),
        allow!(clock_getres, any, "fallback: WASI clock_res_get when the vDSO cannot serve it"),
        allow!(gettimeofday, any, "fallback: realtime clock without the vDSO"),
        allow!(restart_syscall, any, "fallback: a sleep restarted after SIGSTOP/SIGCONT"),
        allow!(ppoll, any, "fallback: our stdin stream when the guest polls (WASI poll_oneoff)"),
    ];
    #[cfg(target_arch = "x86_64")]
    {
        v.push(allow!(open, any, "measured (musl, x86_64): opening module and package files"));
        v.push(allow!(poll, any, "fallback (x86_64): our stdin stream when the guest polls"));
    }
    v
}

/// What a syscall outside the allowlist gets: kill the process, or (measurement builds with the
/// `seccomp-audit` feature, debug only) log it and let it through.
const MISMATCH: SeccompAction =
    if cfg!(feature = "seccomp-audit") { SeccompAction::Log } else { SeccompAction::KillProcess };

/// Is this a measurement build?
pub const AUDIT: bool = cfg!(feature = "seccomp-audit");

fn arch() -> Result<TargetArch, String> {
    std::env::consts::ARCH.try_into().map_err(|e| format!("seccomp: unsupported architecture: {e:?}"))
}

/// Compile both filters.
pub fn programs() -> Result<(BpfProgram, BpfProgram), String> {
    let arch = arch()?;
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
    for a in allowlist() {
        rules.insert(a.nr, (a.rules)());
    }
    let allow = SeccompFilter::new(rules, MISMATCH, SeccompAction::Allow, arch)
        .map_err(|e| format!("seccomp allowlist: {e}"))?;
    let mut enosys: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
    enosys.insert(libc::SYS_clone3, Vec::new());
    let enosys = SeccompFilter::new(enosys, SeccompAction::Allow, SeccompAction::Errno(libc::ENOSYS as u32), arch)
        .map_err(|e| format!("seccomp clone3 filter: {e}"))?;
    let a: BpfProgram = allow.try_into().map_err(|e| format!("seccomp allowlist: {e:?}"))?;
    let b: BpfProgram = enosys.try_into().map_err(|e| format!("seccomp clone3 filter: {e:?}"))?;
    Ok((a, b))
}

/// Install both filters on every thread of the process. The clone3 filter goes first:
/// seccompiler sets `PR_SET_NO_NEW_PRIVS` before each install, which the allowlist forbids.
pub fn install() -> Result<(), String> {
    let (allow, enosys) = programs()?;
    apply_filter_all_threads(&enosys).map_err(|e| format!("seccomp: {e}"))?;
    apply_filter_all_threads(&allow).map_err(|e| format!("seccomp: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fcntl_is_limited_to_flag_commands() {
        // F_SETOWN 8, F_SETSIG 10, F_SETOWN_EX 15, F_SETLEASE 1024, F_NOTIFY 1026, F_SETLK 6,
        // F_OFD_SETLKW 38 (asm-generic values; not every libc target exports all of them).
        for bad in [8, 10, 15, 1024, 1026, 6, 38] {
            assert!(!FCNTL_ALLOWED.contains(&bad), "{bad}");
        }
        let fcntl = allowlist().into_iter().find(|a| a.name == "fcntl").unwrap();
        assert_eq!((fcntl.rules)().len(), FCNTL_ALLOWED.len());
    }

    #[test]
    fn filters_compile() {
        let (a, b) = programs().unwrap();
        assert!(!a.is_empty() && !b.is_empty());
    }

    #[test]
    fn dangerous_syscalls_are_not_allowed() {
        let names: Vec<&str> = allowlist().iter().map(|a| a.name).collect();
        for bad in [
            "socket",
            "socketpair",
            "connect",
            "bind",
            "listen",
            "accept",
            "accept4",
            "sendto",
            "sendmsg",
            "recvmsg",
            "ptrace",
            "process_vm_readv",
            "process_vm_writev",
            "mount",
            "umount2",
            "pivot_root",
            "chroot",
            "unshare",
            "setns",
            "bpf",
            "perf_event_open",
            "keyctl",
            "add_key",
            "request_key",
            "userfaultfd",
            "execve",
            "execveat",
            "fork",
            "vfork",
            "kill",
            "tkill",
            "io_uring_setup",
            "open_by_handle_at",
            "init_module",
            "finit_module",
            "kexec_load",
            "reboot",
            "setuid",
            "setgid",
            "chmod",
            "fchmod",
            "chown",
            "unlink",
            "unlinkat",
            "rename",
            "renameat2",
            "mkdir",
            "mkdirat",
            "symlink",
            "link",
            "seccomp",
            "io_uring_enter",
            "io_uring_register",
            "tgkill",
            "pidfd_open",
            "pidfd_getfd",
            "pidfd_send_signal",
            "fsopen",
            "fsconfig",
            "fsmount",
            "move_mount",
            "open_tree",
            "personality",
        ] {
            assert!(!names.contains(&bad), "{bad} must not be allowed");
        }
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), names.len(), "duplicate entries");
    }
}
