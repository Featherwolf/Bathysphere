// SPDX-License-Identifier: GPL-2.0-or-later
//! A running plugin sandbox seen from outside, the way an attacker inside it would need it not to
//! be (SPEC §5.1): its descriptors, environment, credentials, seccomp and no_new_privs state,
//! namespaces and file-system root, read from `/proc/<pid>`; and the order of isolation versus the
//! first untrusted input, read from an `strace -f` of the launch.

mod common;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use bathys_sandbox::{probe, Isolation, SpawnOptions};
use common::*;

fn status_field(pid: u32, key: &str) -> String {
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    s.lines().find_map(|l| l.strip_prefix(key)).map(|v| v.trim().to_owned()).unwrap_or_default()
}

fn ns(pid: &str, kind: &str) -> String {
    std::fs::read_link(format!("/proc/{pid}/ns/{kind}")).map(|p| p.display().to_string()).unwrap_or_default()
}

#[test]
fn a_running_sandbox_holds_nothing_of_the_host() {
    for mode in modes() {
        let dir = plugin_dir();
        let host_plugin_dir = dir.path().canonicalize().unwrap();
        let s = spec(mode, dir.path());
        let mut sb = Sandbox::launch(&s, &options(), Some(dir));
        sb.init(64);
        let pid = sandbox_pid(sb.process.id());

        // Credentials and the filters: no_new_privs, two seccomp filters (clone3 ENOSYS and the
        // allowlist) in filter mode, no capabilities at all.
        assert_eq!(status_field(pid, "NoNewPrivs:"), "1", "{mode:?}");
        assert_eq!(status_field(pid, "Seccomp:"), "2", "{mode:?}");
        assert_eq!(status_field(pid, "Seccomp_filters:"), "2", "{mode:?}");
        for cap in ["CapInh:", "CapPrm:", "CapEff:", "CapAmb:"] {
            assert_eq!(status_field(pid, cap), "0000000000000000", "{mode:?} {cap}");
        }
        if mode == Isolation::Full {
            assert_eq!(status_field(pid, "CapBnd:"), "0000000000000000", "bwrap --cap-drop ALL");
        }

        // No environment: bwrap --clearenv leaves only the `PWD=/` it sets itself after --chdir;
        // NoBwrap starts with an empty one. (The exec clears even that, and the module's WASI
        // environment is always empty: hostile_wasi.rs.)
        let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap();
        let allowed: &[u8] = if mode == Isolation::Full { b"PWD=/\0" } else { b"" };
        assert!(environ.is_empty() || environ == allowed, "{mode:?}: {}", String::from_utf8_lossy(&environ));

        // Descriptors: stdio pipes, the package (the WASI preopen), the module image and wasmtime's
        // own anonymous memory. No socket, no inherited file of hostd's.
        let mut kinds = BTreeSet::new();
        for e in std::fs::read_dir(format!("/proc/{pid}/fd")).unwrap().flatten() {
            let n: i32 = e.file_name().to_string_lossy().parse().unwrap();
            let target = std::fs::read_link(e.path()).map(|p| p.display().to_string()).unwrap_or_default();
            let kind = if n <= 2 {
                assert!(target.starts_with("pipe:["), "{mode:?}: fd {n} is {target}");
                "stdio pipe".to_owned()
            } else if target == "/plugin" || std::path::Path::new(&target) == host_plugin_dir {
                "package".to_owned()
            } else if target.ends_with(".cwasm") || target.ends_with("runtime.wasm") {
                "module".to_owned()
            } else if target.starts_with("/memfd:") || target.starts_with("anon_inode:") {
                target.split(['(', ' ']).next().unwrap_or("").to_owned()
            } else {
                panic!("{mode:?}: fd {n} points at {target}");
            };
            kinds.insert(kind);
        }
        eprintln!("{mode:?}: open descriptor kinds {kinds:?}");
        assert!(kinds.contains("stdio pipe") && kinds.contains("package"), "{kinds:?}");

        // Namespaces: under bwrap every one is new; NoBwrap shares the user's (that is what makes
        // Landlock and seccomp the only layers there, see escape.rs's depth probes).
        let me = std::process::id().to_string();
        let pid_s = pid.to_string();
        for kind in ["net", "mnt", "pid", "user", "ipc", "uts", "cgroup"] {
            let (theirs, ours) = (ns(&pid_s, kind), ns(&me, kind));
            match mode {
                Isolation::Full => assert_ne!(theirs, ours, "{kind} namespace is shared"),
                Isolation::NoBwrap => assert_eq!(theirs, ours, "{kind}"),
            }
        }

        // The file system it sees: under bwrap only /app, /plugin, /proc, /dev and /tmp (plus the
        // exec's libraries when it is dynamically linked). No /home, /run, /etc, /var.
        if mode == Isolation::Full {
            let root: BTreeSet<String> = std::fs::read_dir(format!("/proc/{pid}/root"))
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            eprintln!("Full: the sandbox's / holds {root:?}");
            for must in ["app", "plugin", "proc", "dev", "tmp"] {
                assert!(root.contains(must), "{root:?}");
            }
            for never in ["home", "run", "etc", "var", "root", "mnt", "media", "srv", "opt", "sys"] {
                assert!(!root.contains(never), "{never} visible: {root:?}");
            }
            let dev: BTreeSet<String> = std::fs::read_dir(format!("/proc/{pid}/root/dev"))
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            for never in ["dri", "input", "snd", "uinput", "hidraw0", "kvm", "mem", "kmsg"] {
                assert!(!dev.contains(never), "/dev/{never} visible: {dev:?}");
            }
            assert_eq!(std::fs::read_link(format!("/proc/{pid}/cwd")).unwrap(), PathBuf::from("/"));
        }
        sb.shutdown();
    }
}

/// The order of a launch, from `strace -f`: no_new_privs, Landlock and both seccomp filters are in
/// place before the exec opens the module or the package, before it reads anything from hostd on
/// stdin, and before it announces `BATHYS-ISOLATION`.
#[test]
fn isolation_is_in_place_before_any_untrusted_input() {
    if probe::find_in_path("strace").is_none() {
        assert!(!sandbox_required(), "strace is not installed and BATHYS_TEST_REQUIRE_SANDBOX=1");
        eprintln!("skipping: strace not installed");
        return;
    }
    for mode in modes() {
        let out = tempfile::tempdir().unwrap();
        let trace = out.path().join("launch.strace");
        let opts = SpawnOptions { scope: Arc::new(StraceScope(trace.clone())), ..SpawnOptions::default() };
        let dir = plugin_dir();
        let host_dir = format!("\"{}", dir.path().display());
        let s = spec(mode, dir.path());
        let mut sb = Sandbox::launch(&s, &opts, Some(dir));
        sb.init(64);
        assert!(sb.command("busy:10").unwrap()["spins"].is_u64());
        sb.shutdown();
        let text = std::fs::read_to_string(&trace).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let exec_path = exec().display().to_string();
        // The exec's own start (inside bwrap the path is /app/bathys-sandbox).
        let start = lines
            .iter()
            .position(|l| {
                l.contains("execve(\"/app/bathys-sandbox\"")
                    || (mode == Isolation::NoBwrap && l.contains(&format!("execve(\"{exec_path}\"")))
            })
            .unwrap_or_else(|| panic!("{mode:?}: no execve of the exec in the trace"));
        let after = |pred: &dyn Fn(&str) -> bool| lines[start..].iter().position(|l| pred(l)).map(|i| i + start);
        let nnp = after(&|l| l.contains("PR_SET_NO_NEW_PRIVS")).expect("no_new_privs");
        let landlock = after(&|l| l.contains("landlock_restrict_self(")).expect("landlock_restrict_self");
        let seccomp = lines[start..]
            .iter()
            .enumerate()
            .filter(|(_, l)| l.contains("seccomp(SECCOMP_SET_MODE_FILTER"))
            .map(|(i, _)| i + start)
            .nth(1)
            .expect("two seccomp filters");
        let announce = after(&|l| l.contains("BATHYS-ISOLATION {")).expect("isolation line");
        let first_stdin = after(&|l| l.contains(" read(0,")).expect("a read of stdin");
        // Landlock's own rule opens are O_PATH (no data is read); everything else counts.
        let reads = |l: &str| l.contains("open") && !l.contains("O_PATH");
        let first_module =
            after(&|l| reads(l) && (l.contains(".cwasm") || l.contains("runtime.wasm"))).expect("the module open");
        let first_package =
            after(&|l| reads(l) && (l.contains("\"/plugin") || l.contains("main.js") || l.contains(&host_dir)))
                .expect("a package open");
        eprintln!(
            "{mode:?}: no_new_privs @{nnp}, landlock @{landlock}, seccomp @{seccomp}, announce @{announce}, \
             module @{first_module}, package @{first_package}, stdin @{first_stdin}"
        );
        assert!(nnp < landlock && landlock < seccomp, "{mode:?}");
        for (what, at) in
            [("announce", announce), ("module", first_module), ("package", first_package), ("stdin", first_stdin)]
        {
            assert!(seccomp < at, "{mode:?}: {what} at line {at} comes before the filter at {seccomp}");
        }
        // Nothing the filter forbids appears after it, except the attempts the kernel refused.
        for l in &lines[seccomp..] {
            for forbidden in
                ["socket(", "connect(", "execve(", "ptrace(", "kill(", "io_uring_setup(", "unshare(", "mount("]
            {
                assert!(!l.split_whitespace().nth(1).unwrap_or("").starts_with(forbidden), "{mode:?}: {l}");
            }
        }
    }
}
