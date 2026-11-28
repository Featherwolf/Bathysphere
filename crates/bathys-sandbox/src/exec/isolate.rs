// SPDX-License-Identifier: GPL-2.0-or-later
//! Isolation the exec applies to itself before it loads any wasm (SPEC §5.1):
//! `PR_SET_NO_NEW_PRIVS`, every capability dropped (a NoBwrap launch by a hostd that was started
//! as root would otherwise keep them all), then Landlock (best ABI available; read-only `/app` and
//! `/plugin`, nothing else; no TCP/UDP; no abstract unix sockets or signals outside the domain),
//! then the seccomp allowlist ([`super::seccomp`]).

use std::os::fd::RawFd;
use std::path::PathBuf;

use landlock::{
    path_beneath_rules, Access, AccessFs, AccessNet, CompatLevel, Compatible, Ruleset, RulesetAttr, RulesetCreatedAttr,
    RulesetStatus, Scope, ABI,
};

use crate::report::IsolationLine;

/// The newest Landlock ABI this build knows; the kernel's own (lower) ABI is used where it is
/// older ("best effort").
const LANDLOCK_ABI: ABI = ABI::V10;
const LANDLOCK_ABI_NUM: u32 = 10;

/// The descriptors above 2 that are open now (read from `/proc/self/fd`), for the escape report.
pub fn open_fds_above_2() -> Vec<RawFd> {
    let mut v: Vec<RawFd> = match std::fs::read_dir("/proc/self/fd") {
        Ok(rd) => rd.flatten().filter_map(|e| e.file_name().to_str().and_then(|n| n.parse().ok())).collect(),
        Err(_) => Vec::new(),
    };
    // The directory handle itself was one of them; it is closed again by now.
    v.retain(|&fd| fd > 2 && fd_is_open(fd));
    v.sort_unstable();
    v
}

/// Is `fd` open?
pub fn fd_is_open(fd: RawFd) -> bool {
    // SAFETY: F_GETFD on an fd number has no side effects.
    unsafe { libc::fcntl(fd, libc::F_GETFD) >= 0 }
}

/// Process hygiene at start (after the selftest token was read): `close_range(3, ~0U, 0)`, clear
/// the environment, and die with the parent.
pub fn hygiene() {
    // SAFETY: close_range only closes descriptors.
    let r = unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) };
    if r != 0 {
        for fd in 3..4096 {
            // SAFETY: closing an fd number that may not be open is harmless.
            unsafe { libc::close(fd) };
        }
    }
    for (k, _) in std::env::vars_os() {
        // Single-threaded here: nothing else reads the environment.
        std::env::remove_var(k);
    }
    // SAFETY: prctl with integer arguments.
    unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong, 0, 0, 0) };
}

/// Are we in a user namespace other than the initial one? (bwrap `--unshare-user` maps only our
/// own uid; the initial namespace maps the whole range.)
pub fn in_new_userns() -> bool {
    match std::fs::read_to_string("/proc/self/uid_map") {
        Ok(s) => {
            let fields: Vec<&str> = s.split_whitespace().collect();
            fields != ["0", "0", "4294967295"]
        }
        Err(_) => false,
    }
}

/// `PR_SET_NO_NEW_PRIVS`.
pub fn no_new_privs() -> Result<(), String> {
    // SAFETY: prctl with integer arguments.
    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1 as libc::c_ulong, 0, 0, 0) } != 0 {
        return Err(format!("PR_SET_NO_NEW_PRIVS: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}

/// Drop every capability: the bounding set (that needs `CAP_SETPCAP`; a process without it has no
/// capability to drop anyway), the ambient set, then the effective, permitted and inheritable
/// sets, and check with `capget` that nothing is left. bwrap's `--cap-drop ALL` already did this
/// for Full isolation; for NoBwrap it matters when hostd runs as root, which the No-root rule
/// forbids but nothing else would stop.
pub fn drop_capabilities() -> Result<(), String> {
    #[repr(C)]
    struct Header {
        version: u32,
        pid: libc::c_int,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Data {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }
    const VERSION_3: u32 = 0x2008_0522;
    for cap in 0..64 as libc::c_ulong {
        // EINVAL past the last capability this kernel has, EPERM without CAP_SETPCAP: both fine.
        // SAFETY: prctl with integer arguments.
        unsafe { libc::prctl(libc::PR_CAPBSET_DROP, cap, 0, 0, 0) };
    }
    // SAFETY: prctl with integer arguments (EINVAL on kernels before 4.3, which have no ambient set).
    unsafe { libc::prctl(libc::PR_CAP_AMBIENT, libc::PR_CAP_AMBIENT_CLEAR_ALL as libc::c_ulong, 0, 0, 0) };
    let mut h = Header { version: VERSION_3, pid: 0 };
    let none = [Data::default(); 2];
    // SAFETY: a version-3 header and two data words, as capset(2) expects; lowering to nothing is
    // always permitted.
    if unsafe { libc::syscall(libc::SYS_capset, &mut h as *mut Header, none.as_ptr()) } != 0 {
        return Err(format!("capset: {}", std::io::Error::last_os_error()));
    }
    let mut now = [Data::default(); 2];
    let mut h = Header { version: VERSION_3, pid: 0 };
    // SAFETY: as above, the kernel fills `now`.
    if unsafe { libc::syscall(libc::SYS_capget, &mut h as *mut Header, now.as_mut_ptr()) } != 0 {
        return Err(format!("capget: {}", std::io::Error::last_os_error()));
    }
    if now.iter().any(|d| d.effective != 0 || d.permitted != 0 || d.inheritable != 0) {
        return Err("capabilities remain after capset".into());
    }
    Ok(())
}

/// Restrict the file system to read-only `paths` (files or directories) and forbid network and
/// cross-domain IPC as far as the kernel's Landlock ABI allows. Returns the ABI in force, `None`
/// when Landlock is unavailable.
pub fn landlock(paths: &[PathBuf]) -> Result<Option<u32>, String> {
    let kernel = crate::sys::landlock_abi();
    let abi = LANDLOCK_ABI;
    let ro = AccessFs::ReadFile | AccessFs::ReadDir;
    let status = Ruleset::default()
        .set_compatibility(CompatLevel::BestEffort)
        .handle_access(AccessFs::from_all(abi))
        .and_then(|r| r.handle_access(AccessNet::from_all(abi)))
        .and_then(|r| r.scope(Scope::from_all(abi)))
        .and_then(|r| r.create())
        .and_then(|r| r.add_rules(path_beneath_rules(paths, ro)))
        .and_then(|r| r.restrict_self())
        .map_err(|e| format!("landlock: {e}"))?;
    match status.ruleset {
        RulesetStatus::NotEnforced => Ok(None),
        RulesetStatus::FullyEnforced | RulesetStatus::PartiallyEnforced => {
            Ok(Some(kernel.unwrap_or(1).min(LANDLOCK_ABI_NUM)))
        }
    }
}

/// Apply everything, in order. `Err` means the sandbox must not run (the caller reports
/// `BATHYS-ISOLATION-FAILED`).
pub fn apply(read_only: &[PathBuf], require_landlock: bool, bwrap: bool) -> Result<IsolationLine, String> {
    let mut line = apply_without_seccomp(read_only, require_landlock, bwrap)?;
    super::seccomp::install()?;
    line.seccomp = true;
    Ok(line)
}

/// no_new_privs and Landlock only. Used by the escape selftest's depth probes, which run fixed
/// code in a disposable child to show what the other layers stop when seccomp is not there; never
/// used for a module.
pub fn apply_without_seccomp(
    read_only: &[PathBuf],
    require_landlock: bool,
    bwrap: bool,
) -> Result<IsolationLine, String> {
    no_new_privs()?;
    drop_capabilities()?;
    for p in read_only {
        if !p.exists() {
            return Err(format!("{} does not exist", p.display()));
        }
    }
    let abi = landlock(read_only)?;
    if abi.is_none() && require_landlock {
        return Err("Landlock is required (--require-landlock) but the kernel does not enforce it".into());
    }
    Ok(IsolationLine { bwrap, landlock_abi: abi, seccomp: false })
}
