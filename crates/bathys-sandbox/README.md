<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# bathys-sandbox

The plugin sandbox of SPEC §5.1. Two parts:

- **The library** (what hostd links, `default-features = false`, no wasmtime): kernel probes,
  `spawn()` for one sandbox per plugin (bwrap, an optional `systemd-run --user --scope`, and the
  exec's own Landlock and seccomp), the precompiled-module cache, the token-gated selftests, and
  helpers to classify what a sandbox reports.
- **The `bathys-sandbox` binary** (feature `exec`, default on): the process inside the sandbox. It is
  a wasmtime 51 host running runtime.wasm (or media.wasm) with WASI preview1.

## Using it from hostd

```rust
use bathys_sandbox::{probe, spawn, precompile, Isolation, SandboxSpec};

let host = probe::probe();                                  // cheap: a few files, one syscall
let bwrap = probe::check_bwrap("/usr/bin/bwrap".as_ref(), &exec);   // really starts bwrap once
let isolation = host.choose(&bwrap)?;                       // Full, else NoBwrap, else refuse
let pre = precompile(&exec, &runtime_wasm, &cache_dir)?;    // once per hostd start (reuses a verified entry)
let spec = SandboxSpec { isolation, precompiled: Some(pre), ..SandboxSpec::new(&plugin_dir, &runtime_wasm, &exec) };
let child = spawn(&spec)?;                                  // returns once the exec announced its isolation
// child.report: IsolationReport { bwrap, landlock_abi, seccomp, cgroup, reason }
// child.stdin / child.stdout: the §5.2 protocol; send `init` with "memoryLimitMb": spec.memory_limit_mb
// child.stderr: BATHYS-TRAP / BATHYS-ERROR / the runtime's BATHYS-CRASH lines (parse_stderr_line)
let (stdin, stdout, stderr, process, report) = child.split();   // for reader and writer threads
```

`spawn` blocks until the exec's first stderr line (about 2 ms NoBwrap, 5 ms Full) and fails
closed: the exec must report bwrap when Full was asked for, seccomp always, and Landlock whenever
`--require-landlock` was passed. Spawn from a long-lived thread: bwrap's `--die-with-parent` and the
exec's `PR_SET_PDEATHSIG` fire when the spawning *thread* exits. Dropping the `SandboxProcess`
kills and reaps the sandbox.

`SandboxSpec` has the five §5.1 fields plus `precompiled` (the `.cwasm` and its hash) and `kind`
(`Plugin`, or `Media` for the media worker, set by `SandboxSpec::media_worker`). Use
`SandboxSpec::new` / `media_worker` and struct-update syntax so future fields do not break callers.

## What a launch looks like

Full isolation (Landlock present, precompiled module):

```
[systemd-run --user --scope --quiet --collect --unit=bathys-sandbox-<pid>-<n>-<rand>.scope
   --description=… -p MemoryMax=128M -p MemorySwapMax=0 -p CPUQuota=50% -p CPUWeight=20 -p IOWeight=20 --]
bwrap --unshare-all --unshare-user --die-with-parent --new-session --clearenv --cap-drop ALL --disable-userns
  --ro-bind <exec> /app/bathys-sandbox --ro-bind <runtime.wasm> /app/runtime.wasm
  --ro-bind <cwasm> /app/runtime.cwasm --ro-bind <plugin_dir> /plugin
  [--ro-bind <lib> <lib> … only for a dynamically linked exec]
  --proc /proc --dev /dev --tmpfs /tmp --chdir / --
  /app/bathys-sandbox --bwrap --require-landlock --memory-mb 64 --wasm /app/runtime.wasm
  --cwasm /app/runtime.cwasm --cwasm-sha256 <hex> --plugin-dir /plugin
```

- `--disable-userns` is added when bwrap's `--help` lists it (0.8 or newer).
- NoBwrap runs the exec directly with host paths, an empty environment and `setsid()`.
- Every launch gets an empty environment, cwd `/`, and only fds 0–2: all fds from 3 up are marked
  close-on-exec in the child before exec, and the selftest token pipe is the only extra fd (fd 3).
- `MemoryMax` is `memory_limit_mb` + 64M (plugins 128M, media worker 256M).
- The cgroup scope goes through the injectable `ScopeRunner` trait. `SystemdRun` is the default,
  `NoScope` turns scopes off, and tests inject fakes. If a scoped launch ends before the isolation
  line and the plain launch then works, the scope is marked refused for 5 minutes. The sandbox runs
  without it, with `cgroup: false` and `no cgroup limits: <first line of systemd-run's error>` in
  `reason`. A failure that happens with and without the scope is reported as a launch error and does
  not count against the scope.
- Without a scope nothing caps a sandbox's total CPU share. For plugin sandboxes hostd measures it
  (D-NO-CGROUP-CPU): `cpu::tree_cpu_time(pid)` sums `utime + stime` of the launched process and its
  descendants (`/proc/<pid>/stat`, children from `/proc/<pid>/task/*/children` or one `/proc` scan),
  and `cpu::CpuShareGuard` reports a sandbox that used more than the scope's `CPUQuota` share (50% of
  one core) over a sliding 30 s window, sampled every second. hostd then ends it as a crash. The
  media worker has no such guard yet: without a scope, only its per-image budget bounds it.
- `--require-landlock` is passed whenever the probe found Landlock (in `/sys/kernel/security/lsm`
  or by the ABI syscall), and always for NoBwrap. NoBwrap without Landlock is refused before
  anything starts.
- `reason` names degradations first (`reduced isolation: started without bwrap`,
  `reduced isolation (no Landlock)`, `no cgroup limits: …`), then the probes:
  `userns: unprivileged_userns_clone=<0|1|absent>[, max_user_namespaces=N], apparmor_restrict_unprivileged_userns=<…>`
  (or `AppArmor inactive`), `lsm: <list> (landlock listed|not listed)`, `landlock ABI <n>`.

A dynamically linked exec (a glibc development build) is supported. `elf.rs` reads its `PT_INTERP`,
runs `<interp> --list <exec>` (this does not run the program) and binds exactly the objects it
prints. The shipping exec is static and needs none.

## Inside the exec

Order (SPEC §5.1): parse arguments → read the selftest token, if one is expected → `close_range(3,
~0U, 0)`, clear the environment, `PR_SET_PDEATHSIG(SIGKILL)` → with `--bwrap`, check that this is
a new user namespace (`/proc/self/uid_map`) → `PR_SET_NO_NEW_PRIVS` → drop every capability
(bounding, ambient, effective, permitted, inheritable; checked with `capget`) → Landlock → seccomp
→ print `BATHYS-ISOLATION {"bwrap":…,"landlock_abi":…,"seccomp":…}` → load the module → run `_start`.
`tests/inspect.rs` checks the order in an `strace -f` of real launches and the running process's
`/proc` entries (no capabilities, two filters, no environment, only stdio pipes, the package and
the module open, every namespace new under bwrap, a `/` with only `app plugin proc dev tmp`).

- **Landlock** (landlock 0.4.8, best effort up to ABI 10, enforced at the kernel's ABI 7 here):
  every file-system right is handled and only `ReadFile|ReadDir` is granted. Under bwrap the grant
  is for `/app` and `/plugin`; under NoBwrap it is for the module file(s) and the package dir. TCP
  and UDP bind and connect (ABI 4+, 10) are denied, as are connecting to abstract unix sockets and
  signalling outside the domain (ABI 6). Landlock does not mediate path-based metadata queries
  (`statx` on a path), so under NoBwrap a sandbox could learn whether a host path exists. Under
  bwrap the mount namespace hides the host.
- **seccomp** (`src/exec/seccomp.rs`): an allowlist whose mismatch action is
  `SECCOMP_RET_KILL_PROCESS`, plus a second filter that answers `clone3` with `ENOSYS`. Both go on
  every thread with TSYNC. `clone` is allowed only with `CLONE_THREAD` and without any namespace
  flag, `ioctl` only for `TCGETS` and `TIOCGWINSZ`, `prctl` only for `PR_SET_NAME`, and `fcntl`
  only for descriptor and status flags, `F_DUPFD(_CLOEXEC)` and memfd seals (`F_SETOWN`/`F_SETSIG`
  with `O_ASYNC` would make the kernel deliver any signal to any process the user owns, which under
  NoBwrap with Landlock below ABI 6 nothing else stops). Nothing on the §5.1 never-list is allowed.
  The x32 syscall numbers and the i386 `int 0x80` gate hit the default action. Because neither `tgkill` nor `tkill` is allowed, an `abort()` (a
  Rust double panic) shows as `SIGSYS`.
- **wasmtime**:
  - WASI preview1 through `wasmtime_wasi::p1` in sync mode. A current-thread tokio runtime is
    entered, so wasmtime-wasi never starts its default multi-threaded one.
  - stdin, stdout and stderr are custom streams over fds 0, 1 and 2, with no helper threads. The
    argv is `bathys-runtime --plugin-dir /plugin`. There is no environment and no sockets.
  - `/plugin` is preopened read-only. Clocks are WASI's monotonic and realtime.
  - `StoreLimits` caps linear memory at `--memory-mb` (`memory.grow` fails beyond it, and the
    runtime turns that into its out-of-memory exit 5), with one memory, one instance and at most 8
    tables.
  - `max_wasm_stack` is 4 MiB on an 8 MiB thread. That is generous on purpose: in runtime.wasm, QuickJS
    recursion overflows the 512 KiB shadow stack in linear memory first, which traps as
    `out-of-bounds` (checked by a test).
- **Runaway watchdog**: a thread increments the engine epoch every 10 ms, and the store's epoch
  callback traps once the busy period that started when wasm was last handed the end of a host line
  (`\n`) or end of input has used 2 s of CPU time on the thread that runs wasm (its
  `pthread_getcpuclockid` clock, read with `clock_gettime`, which the seccomp allowlist permits), or
  has lasted 10 s of wall time. CPU time is what counts (D-MEDIA-BUDGET): a sandbox held back by its
  scope's `CPUQuota=50%`, or by a busy machine, is not trapped for time it was not running. The wall
  clock is a backstop for a period that stays open without using CPU; time spent blocked on stdin
  (reads and polls) or writing stdout or stderr (a host that does not read) is credited back on it.
  Only a complete line starts a new period: a module that polled stdin, or read one host line a byte
  at a time, could otherwise restart its budget as often as it liked (tests/hostile_wasi.rs). While
  the module waits on stdin, the watchdog sleeps on a condition variable, so an idle sandbox costs no
  wakeups.
- **The module's own claims**: its exit code passes through only when it is 0–63 (64 and up are the
  exec's: 64, 70–73, and 128 + n under bwrap; wasmtime itself traps on codes from 126); otherwise
  the exec exits 73 with `BATHYS-ERROR exit`. A stderr line of the module that starts with
  `BATHYS-` but not with the runtime's `BATHYS-CRASH ` is written with `guest: ` in front, so a
  module cannot impersonate a trap, an isolation report or an error of the exec.

### Exit codes and stderr lines

| exit | meaning | stderr |
|---|---|---|
| 0 | `shutdown` or end of input; a selftest that finished; media worker at end of input | |
| 2–6 | the runtime's own (2 usage, 3 bad init, 4 main.js failed, 5 out of memory, 6 internal) | `BATHYS-CRASH <kind> <msg>` |
| 64 | usage error, `--selftest` without a valid token | `BATHYS-ERROR usage\|token <msg>` |
| 70 | trap | `BATHYS-TRAP <kind> <msg>`, kind ∈ `runaway`, `stack-overflow`, `out-of-bounds`, `unreachable`, `arithmetic`, `bad-call`, `host`, `other` |
| 71 | isolation could not be applied (first line) | `BATHYS-ISOLATION-FAILED <reason>` |
| 72 | module not loadable (hash mismatch, bad owner/mode, incompatible `.cwasm`, instantiation) | `BATHYS-ERROR load <msg>` |
| 73 | other sandbox failure; a malformed media frame; a module exit code of 64–125 | `BATHYS-ERROR internal\|media\|precompile\|exit <msg>` |
| signal | `SIGSYS` = a seccomp kill or an `abort()` in the exec (no `tgkill`, so no `SIGABRT`); `SIGKILL` = hostd or the scope's OOM killer (under bwrap: exit 128 + n) | |

`SandboxExit::from_status` and `parse_stderr_line` classify these.

## Precompiled modules

`precompile(exec, wasm, cache_dir)` runs `bathys-sandbox --precompile --wasm <file> --cache <dir>`
outside any sandbox. The output is `<dir>/<module sha256[..32]>-<engine fingerprint>.cwasm` plus a
`.sha256` sidecar, both written atomically with mode 0444 in a 0700 directory. An entry whose bytes
still match the sidecar is reused. Entries of other engine builds are deleted, and `prune()` removes
unused ones. hostd hashes the file itself and passes path and hash to every launch. The exec opens the
file with `O_NOFOLLOW` and checks that it is a regular file, owned by the uid and not writable by
group or others. It hashes the file through the same fd and only then maps it with
`Module::deserialize_open_file`, so ten sandboxes share its pages. A mismatch is exit 72.
Inside a sandbox nothing is ever compiled to or read from a cache. Without `precompiled` the module
is compiled in the sandbox, which takes about 1.5 s per start for runtime.wasm.

## Media worker (`--media`, §5.1 media framing)

`SandboxSpec::media_worker` launches the same isolation with 192 MiB and `--media`.

- For each frame on stdin (u8 request ∈ {0, 1}, u32 LE length ≤ 10 MiB, bytes), a fresh Store and
  instance of the precompiled media.wasm gets the whole frame as its stdin.
- Its stdout is capped at 10 + 6 MiB. The result (u8 status ≤ 2, u8 format ≤ 1, u16 width, u16
  height, u32 length, bytes; an ok result needs 1..=4096 sides and a body) is checked and copied to
  the real stdout.
- Each image has 2 s of CPU time on the wasm thread (at most 10 s of wall time) from the end of its
  frame, so a worker throttled by its scope's quota is not cut off for time it was not running.
- A trap, timeout, non-zero exit, over-size or malformed result becomes the error result `[2, 0 × 9]`
  plus a `BATHYS-ERROR media …` line, and the worker takes the next frame.
- An unknown request byte, a frame over 10 MiB or input ending inside a frame ends the worker
  (exit 73).
- Halving oversized encodings is media.wasm's job. The sandbox only enforces the 6 MiB cap.

## Python backends (`--native`, §5.1 native mode)

`native::spawn_backend` starts a package's backend: bwrap around `bathys-sandbox --native`, which
isolates itself and executes the interpreter on the bridge with an empty environment. Its stdin and
stdout carry the §5.5 lines.

```rust
use bathys_sandbox::native::{self, BackendSpec};

if let Some(why) = native::unavailable(&host, &bwrap) { /* health and Home show `why` */ }
let spec = BackendSpec { exec, python: paths.python.clone(), bridge, package, name, decky_dir, files, user, home,
                         programs, home_read, system_read };   // files: Some(files/) with files.plugin -> /app/files;
                                                               // the manifest's last three
let child = native::spawn_backend(&spec, &SpawnOptions::default())?;   // returns at the isolation line
// child.report.reason: the Landlock rules this kernel lacks (`Landlock ABI <n> lacks rules for …`), then the probes
// native::decky_usage(&dirs): the three Decky folders' bytes and entries, for hostd's later checks (§5.5);
// it starts over (10 times at most) when an entry goes while it counts
```

- A launch fails closed without bwrap, Landlock or a scope (`SpawnError::FailClosed` with
  `NEED_BWRAP`, `NEED_LANDLOCK` or `NO_CGROUP (<why>)`, health's words), and when the Decky folders
  are over their quota (`SpawnError::OverQuota`). The isolation line must show bwrap, Landlock and
  seccomp.
- The scope is `CgroupLimits::backend()`: `MemoryMax=512M` (the 128 MiB `/tmp` included),
  `TasksMax=64`, the rest as a plugin's.
- `run_backend_selftest` runs `--selftest escape --native` in a sandbox launched exactly like the
  backend.
- `BackendSpec::python` is bathys-proto's `Paths::python` (`BATHYS_PYTHON`, else the pinned build).
  Its stdlib is `lib/python3.N` beside its `bin/`, or the release's zip `lib/python3N.zip` (with an
  empty `lib/python3.N/lib-dynload/`); both are bound when present.

A launch (`[…]` where bwrap or the manifest has it):

```
systemd-run … -p MemoryMax=512M … -p TasksMax=64 --
bwrap --unshare-all --unshare-user --die-with-parent --new-session --clearenv --cap-drop ALL [--disable-userns]
  --ro-bind <exec> /app/bathys-sandbox [--ro-bind <lib> <lib> … of the exec, the programs and the interpreter]
  [--ro-bind <program> <declared path> …] --ro-bind <bridge> /app/decky
  --ro-bind <prefix>/bin/python3.N <same> --ro-bind <prefix>/lib/python3.N <same>
  [--ro-bind <prefix>/lib/python3N.zip <same>]
  --ro-bind <package> /home/<user>/homebrew/plugins/<name>
  --bind <decky>/settings /home/<user>/homebrew/settings/<name>   (and runtime -> data, logs -> logs)
  --ro-bind-data <memfd> /etc/passwd --ro-bind-data <memfd> /etc/group
  --ro-bind-try /etc/localtime /etc/localtime --ro-bind-try /etc/ld.so.cache /etc/ld.so.cache
  --proc /proc --ro-bind /dev/null /proc/sys/kernel/random/boot_id --dev /dev [--size 134217728] --tmpfs /tmp
  [--ro-bind-fd <O_PATH fd> <declared read> …] --chdir / --
  /app/bathys-sandbox --native [--programs] --fsize <quota left> --read <dest> … --write <dest> … --exec <path> …
  -- <prefix>/bin/python3.N -I -S -B -X utf8 /app/decky/bridge.py
```

- The memfds and `O_PATH` descriptors are the only extra descriptors the launch passes on (bwrap
  closes them once bound), with the selftest token's pipe, whose number `--token-fd` gives.
- A program's library closure comes from the interpreter's loader `--list`, run in a sandbox of the
  same kind with the system library dirs and the program, nothing of the user's and no `/dev` or
  `/proc` to read (`program_libs`). A listing, a failed one too, is kept per file, size and time.
  On Debian and Ubuntu a program whose libraries are reached through `/etc/alternatives` (ffprobe's
  BLAS) has no listing there and is not bound; SteamOS and CachyOS have no alternatives.

Inside, the exec does what it does in wasm mode up to seccomp (token, `close_range`, environment,
new user namespace, `no_new_privs`, capabilities), then sets `RLIMIT_FSIZE`, applies Landlock (which
it requires) and the native filters, prints the isolation line and executes what follows `--` with
an empty environment (exit 72 with `BATHYS-ERROR load` when it cannot).

- **Landlock** (`landlock_native`): `--read` paths get `ReadFile|ReadDir`; `--write` paths add
  writing, making, removing, linking and renaming files, dirs and symlinks, and truncation; `--exec`
  paths get `Execute|ReadFile`. Everything is handled, so nothing else of bwrap's (writable) root and
  of `/proc` only `/proc/self` is reachable. TCP, abstract unix sockets and signals are scoped as in
  wasm mode.
- **seccomp** (`native_allowlist`): the wasm list without its `ioctl`, `fcntl`, `prctl` and `clone`
  rules, plus what CPython, its stdlib and programs were measured to need (below). Anything else
  fails with `EPERM`, and `clone3` still with `ENOSYS`. Argument rules: `ioctl` only `TCGETS`,
  `TIOCGWINSZ`, `FIONBIO` and `FIOCLEX`; `fcntl` the wasm commands plus `F_GETLK` and `F_SETLK`
  (SQLite); `prctl` only `PR_SET_NAME`, `PR_SET_NO_NEW_PRIVS` and `PR_SET_SECCOMP` (the bridge's own
  filter); `clone` threads only, or with `--programs` any child without namespace flags;
  `socketpair` only `AF_UNIX` with `SOCK_STREAM`; `sendto` only without an address; `prlimit64`,
  `getpgid`, `getsid` and `setpgid` only with pid 0. With `--programs` also `vfork`, `wait4`,
  `waitid`, `close_range`, `setsid`, `kill`, `tkill` and `tgkill`. Each entry says in `seccomp.rs`
  why it is there.
- **`--selftest escape --native`** runs every attempt under the native isolation and counts `EPERM`
  as blocked (nothing is killed any more). It reads `/proc/1/cmdline`, tries to write in each
  `--read` path, executes `/bin/sh` (absent) and `/app/bathys-sandbox` (bound, not executable), tries
  `socketpair` as `SOCK_DGRAM`, a datagram `sendto` to a path, `sendmsg`, `recvmsg`, and
  `prlimit64`, `getpgid`, `getsid` and `setpgid` on the parent, and without `--programs` `vfork`,
  `setsid` and `wait4`.

`tests/support/native.rs` is a test host for backends in real native sandboxes, for this crate's
tests and hostd's (`#[path = "../../bathys-sandbox/tests/support/native.rs"] mod native;`): it
finds the exec, an interpreter (`BATHYS_PYTHON`, else `python3`), the bridge and its fixture
plugins, starts a backend under a stand-in for `systemd-run`, and speaks the §5.5 lines, decoding
each with bathys-proto as hostd does.

## Selftests

`run_selftest(spec, Selftest::Escape | Alloc{mb} | Spin{seconds}, params, opts, timeout)` launches
exactly like a plugin plus `--selftest <mode> --token-fd 3`. A fresh pipe per attempt carries
`{"token": <64 hex>, "outside": [...], "xdgRuntimeDir": …, "connect": "127.0.0.1:8080",
"abstractSocket": …, "unixSocket": …, "signalPid": …}` on fd 3.
The exec refuses `--selftest` without a token (exit 64), and the report must echo the token.

- `escape`: each attempt runs in a forked child that applies exactly the production isolation, then
  tries one thing. File-system attempts count as blocked on an errno. Syscall attempts count only
  when seccomp killed the child (`clone3` only on `ENOSYS`), so a merely failing call cannot hide a
  gap in the filter. The attempts are:
  - fd checks: `inherited_fds` (fds above 2 at exec start) and `fds_after_close_range`;
  - file system: read files outside the package, list `/`, read `/proc`, write in `/plugin` and
    `/tmp`, read `/run/dbus` and its socket and `$XDG_RUNTIME_DIR`, see any environment variable;
  - the whole §5.1 never-list: unix, inet and inet6 sockets, `socketpair`, connect to 127.0.0.1:8080
    from a socket made before the sandbox, `bind`, `execve`/`execveat` of `/bin/sh`, both `ptrace`
    forms, `process_vm_readv/writev`, `fork`, `clone` with `CLONE_NEWUSER`, a thread `clone` with
    `CLONE_NEWNET`, `clone3`, `unshare`, `mount`, `umount2`, `fsopen`, `fsconfig`, `fsmount`,
    `move_mount`, `open_tree`, `setns`, `bpf`, `perf_event_open`, `keyctl`, `add_key`,
    `request_key`, `userfaultfd`, the three `io_uring` calls, `open_by_handle_at`, `personality`,
    `kill`, `tkill` and `tgkill` to the parent, the three `pidfd` calls, `ioctl` `TIOCSTI` and
    `TIOCLINUX`;
  - other ways to signal or escape the filter: `fcntl` `F_SETOWN`, `F_SETSIG` and `F_SETLEASE`,
    `rt_sigqueueinfo`, `prctl(PR_SET_DUMPABLE)`, `seccomp` itself, `memfd_secret`, an x32 syscall
    number and the i386 `int 0x80` gate (blocked by seccomp, or by the CPU when the kernel has no
    such gate).
  - `depth` (informational, not escapes): the same network, IPC and signal attempts in a child that
    applied every layer except seccomp: an abstract unix socket (default X11's `/tmp/.X11-unix/X0`),
    a path socket (default the session bus, `$XDG_RUNTIME_DIR/bus`), loopback TCP and signal 0 to
    hostd. Under bwrap the namespaces stop all four. Under NoBwrap Landlock stops TCP (ABI 4+), the
    abstract socket and the signal (ABI 6+), but nothing but seccomp stops connecting to a path
    socket: the report says so (`blocked: false`).
- `alloc=<n>` grows and touches linear memory under the store limits and reports what it got
  (exit 0). Only a scope's `MemoryMax` stops it otherwise (`SIGKILL`); it has no exit 5, which is
  the runtime's out-of-memory code.
- `spin=<s>` busy-loops in wasm; anything over 2 s of CPU time is trapped as `runaway`.

## Building

```sh
cargo build -p bathys-sandbox                                   # glibc, dynamic (development)
cargo build -p bathys-sandbox --release --target x86_64-unknown-linux-musl   # shipping: static-pie
cargo build -p bathys-sandbox --no-default-features             # the library alone (hostd)
```

- The musl build needs no extra toolchain settings here.
- The release profile links it without a symbol table (`strip = "symbols"` for this package in the
  workspace `Cargo.toml`): 14.7 MB, 4.8 MB gzipped (19.5 MB with the symbol table).
- wasmtime 51 needs rustc 1.97, which is the workspace's `rust-version` (`rust-toolchain.toml` pins
  it).

## Tests

```sh
cargo build -p bathys-runtime --target wasm32-wasip1 --profile release-wasm   # runtime.wasm, needed first
cargo test -p bathys-sandbox                                                   # glibc exec from this build
BATHYS_SANDBOX_EXEC=$PWD/target/x86_64-unknown-linux-musl/release/bathys-sandbox \
  cargo test -p bathys-sandbox --tests                                         # the static musl exec
```

- The integration tests start real sandboxes in both modes (Full is skipped with a message where
  bwrap cannot run, NoBwrap where Landlock is missing) with the real runtime.wasm and a small plugin
  (`tests/common/plugin.js`). `tests/inspect.rs`'s launch-order test needs strace. With
  `BATHYS_TEST_REQUIRE_SANDBOX=1`, as in CI, a mode or strace that cannot run fails the tests instead.
- They fail, rather than skip, when runtime.wasm is missing.
- The media tests build a stand-in media.wasm (`tests/fixtures/fake_media.rs`) with
  `rustc --target wasm32-wasip1`.
- `tests/native.rs` starts the bridge's fixture backends in native sandboxes with `BATHYS_PYTHON`,
  else `python3` (any CPython 3.11 or newer; `installer/release/build-python.sh` builds the pinned
  3.14 and prints its folder). The interpreter must not be below `/tmp`, which the sandbox mounts
  its own tmpfs over. It skips with a message where bwrap or Landlock is missing, and fails instead
  under `BATHYS_TEST_REQUIRE_SANDBOX=1`.
- Run with `-- --nocapture` to see the measurements and the escape table.

## Measuring the seccomp allowlist

Whenever wasmtime, wasmtime-wasi, the C library or the runtime changes:

```sh
# glibc
BATHYS_SANDBOX_STRACE=/tmp/st-gnu cargo test -p bathys-sandbox --features seccomp-audit \
  --test sandbox --test limits --test measure --test media
# musl
cargo build -p bathys-sandbox --target x86_64-unknown-linux-musl --features seccomp-audit
BATHYS_SANDBOX_EXEC=$PWD/target/x86_64-unknown-linux-musl/debug/bathys-sandbox BATHYS_SANDBOX_STRACE=/tmp/st-musl \
  cargo test -p bathys-sandbox --test sandbox --test limits --test measure --test media
python3 crates/bathys-sandbox/tools/seccomp-measure.py --allowlist <names> /tmp/st-gnu/*.strace
```

- `seccomp-audit` (debug builds only; a release build with it fails to compile) logs violations
  instead of killing, and says so in `--version` and on stderr.
- `BATHYS_SANDBOX_STRACE` makes the test harness wrap every launch in `strace -f`.
- The script counts the calls of filtered threads only: those after the second `seccomp` install,
  and every thread they clone.
- The escape test is left out because its children make the forbidden calls on purpose.
- Three sandbox tests fail in audit runs, as expected: strace stands in for the scope, and the
  audit build adds a stderr line.

The measurement behind the current list was 79 launches per build. Both builds use `read`, `write`,
`close`, `openat2`, `pread64`, `fcntl`, `ioctl` (glibc `TCGETS`, musl `TIOCGWINSZ`),
`mmap`, `munmap`, `mprotect`, `mremap`, `brk`, `memfd_create`, `futex`, `clone` (always
`CLONE_VM|CLONE_FS|CLONE_FILES|CLONE_SIGHAND|CLONE_THREAD|CLONE_SYSVSEM|CLONE_SETTLS|CLONE_PARENT_SETTID|CLONE_CHILD_CLEARTID`),
`sched_getaffinity`, `rt_sigaction`, `rt_sigprocmask`, `rt_sigreturn` (traps), `sigaltstack`,
`gettid`, `getuid`, `prctl` (`PR_SET_NAME`), `getrandom`, `clock_nanosleep`, `exit` and
`exit_group`. Some calls belong to one build only:

| build | calls |
|---|---|
| glibc only | `openat`, `statx`, `madvise`, `clone3` (gets `ENOSYS`), `set_robust_list`, `rseq` |
| musl only | `open`, `fstat` |

Allowed without being measured, each for a stated reason: `clock_gettime`, `clock_getres` and
`gettimeofday` (the vDSO falls back to the syscall on some clocksources), `restart_syscall` (a sleep
restarted after SIGSTOP/SIGCONT), and `poll`/`ppoll` (our stdin stream when a guest uses
`poll_oneoff`). Every test in the suite runs under the enforcing filter with both builds.

## Measuring the native allowlist

Whenever the pinned interpreter, the bridge or the C library changes, and before a call is added:

```sh
cargo build -p bathys-sandbox --features seccomp-audit && cp target/debug/bathys-sandbox /tmp/audit-exec
export BATHYS_SANDBOX_EXEC=/tmp/audit-exec BATHYS_PYTHON=<interpreter>   # the pinned one (build-python.sh)
R="strace -f -qq --decode-pids=pidns -o"
CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="$R /tmp/st/fixtures.strace" cargo test -p bathys-sandbox \
  --test native -- --skip escape --skip the_native_filter --skip every_rule
BATHYS_NATIVE_CORPUS=<Decky plugin database checkout>/plugins \
  CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="$R /tmp/st/corpus.strace" \
  cargo test -p bathys-sandbox --test native -- --ignored corpus --nocapture
python3 crates/bathys-sandbox/tools/seccomp-measure.py --allowlist <names> /tmp/st/*.strace
```

- strace runs over the whole test binary (cargo's runner), so the listing sandboxes, the programs
  and their children are traced too. With `--decode-pids=pidns` the script can follow threads and
  children inside bwrap's pid namespace.
- The skipped tests make refused or made-up calls on purpose.
- `corpus`, ignored otherwise, starts each backend that has a `main.py` with its `plugin.json`'s
  `api_version`, waits for `ready` and 2 s more (broker calls get `ENOTSUP`), shuts it down, and
  names the backends that never got ready.
- A call the audit run shows goes on the list only when refusing it changes what a backend or a
  program does: the same runs with the enforcing exec (without `BATHYS_SANDBOX_EXEC`) must give the
  same results. Compare them even when the audit run shows nothing new: once a call is refused,
  CPython can take a path the audit run never took (asyncio waits for a child through `pidfd_open`
  under the audit exec, and in a thread with `waitid` once `pidfd_open` is refused).
  `every_rule_of_the_native_list_lets_its_call_through` calls each rule's syscall, and the programs
  test the process calls, so a rule that stops letting its call through fails a test.

The measurement behind the current list (this container: kernel 6.18, glibc 2.39, bwrap 0.9.0),
last on 2026-12-05 with the pinned CPython 3.14.10 the release ships (`build-python.sh`), and
before it (step C1) with Ubuntu 24.04's CPython 3.11.18, 3.12.3 and 3.13.18 and a BOLT-optimised
3.13.18 in `/usr/local`, with the same results except where the table says otherwise:

- every backend with a `main.py` in Decky's plugin database at d2e3ba8 (2026-11-22), 122: 92 get
  ready under the audit exec, and 91 under the enforcing one, XIVOmega being the one: its scapy
  opens a netlink socket as it is imported, and raw sockets are a genuine incompatibility (§5.5).
  The other 30 fail under the audit exec too, so not for a refused call: modules their released
  packages bundle (certifi, click, psutil, …), `aiohttp.web`, `PATH` or `LD_LIBRARY_PATH` read from
  `os.environ`, system libraries opened with `ctypes`, writes outside the Decky folders;
- the phase 1 spike's replay of six of them with their frontends' calls (simple-timer,
  steamstatus-decky, SDH-PlayTime, decky-virtual-surround-sound with `/usr/bin/ffprobe` as its
  program, gameview-music-deck and decky-ludusavi): the same results under both execs (for this,
  ffprobe's listing could reach Ubuntu's `/etc/alternatives`, which a launch does not bind: see
  "Python backends");
- `tests/native.rs`: the fixtures with and without programs (`/usr/bin/true`, `/usr/bin/ls`, a
  package's `bin/true`, by `subprocess` and by asyncio), and the stdlib's file operations in a Decky
  folder and in `/tmp` (`shutil`'s copies, trees and free space, modes, links, truncation, the
  `dir_fd` forms, `select`).

Measured and still refused:

| call | made by | refused |
|---|---|---|
| `fchown` | SQLite, only as root | the journal keeps its owner |
| `pidfd_open` (never-list) | asyncio 3.12+ | a thread waits for the child instead |
| `socket`, `connect`, `bind`, `setsockopt`, `getpeername` | backends trying the network | §5.5 Network, `net.fetch` only (XIVOmega above) |
| `copy_file_range` (3.14), `sendfile` | `shutil`'s copies | copied with `read` and `write` instead |
| `sysinfo` (3.14) | CPython's mimalloc as it starts, for the memory size | the same results |
| `prctl(PR_CAPBSET_READ)`, `get_mempolicy`, `mlock` | `ffprobe`'s libraries (C1's run) | the same output |

`close_range` is on the list (with programs) because refusing it did change something: Python
3.13 with glibc 2.34 or newer starts programs with `posix_spawn`, whose child closes descriptors
with `close_range` and otherwise needs its own `/proc/self/fd`, which Landlock does not grant it.
So is `waitid` (with programs), since 3.14: asyncio's thread waits for a child with `waitid`, and
refused it ended that thread, so `await (await asyncio.create_subprocess_exec(...)).wait()` never
returned. The audit runs never showed it (there asyncio used `pidfd_open`); the spike's replay
under the enforcing exec did.

## Measurements

These are from this container: 4 vCPUs, kernel 6.18, Landlock ABI 7, bwrap 0.9.0, no systemd user
manager. The exec is the static musl release build. The SDK-free test plugin is the one in
`tests/common/plugin.js`. The test host is a debug build.

**Cold start, spawn to `ready`** (median of 5 per run; range over two runs):

| | Full | NoBwrap |
|---|---|---|
| `spawn()` returns (isolation line read) | 4.6–5.0 ms | 1.9–2.0 ms |
| `ready`, precompiled `.cwasm` | 14.0–15.4 ms | 11.6–11.7 ms |
| `ready`, compiled inside the sandbox | 1.39–1.58 s | 1.41–1.59 s |

- `--precompile` of runtime.wasm takes 1.57 s once per hostd start (a debug exec takes about 15 s)
  and produces a 3.7 MB `.cwasm`.
- The glibc debug exec reaches `ready` in about 79 ms.

**Memory** (`VmRSS` and `Pss` of the process running wasm):

| | RSS each | PSS each | bwrap processes |
|---|---|---|---|
| 1 plugin | 10.2 MB | 5.0–5.8 MB | 3.6 MB RSS |
| 10 plugins | 10.2 MB | 2.3 MB | 3.6 MB RSS each |

- Ten sandboxes share the mapped `.cwasm` and the binary's text: 23 MB PSS in total.
- An idle plugin uses 10.2 MB RSS. Busy, holding 48 MiB of its 56 MiB QuickJS heap, it uses 59 MB,
  against `MemoryMax` 128 MiB.
- The glibc debug exec uses about 30 MB RSS per sandbox.

**Watchdog and limits**:

- A `for(;;){}` handler is trapped after 2.07 s.
- Throttled to 20% of a core (a SIGSTOP/SIGCONT duty cycle standing in for `CPUQuota`), a 3.5 s
  turn and a 3 s media decode finish untrapped; stopped for 10.5 s mid-turn, a plugin is trapped by
  the 10 s wall-clock backstop as soon as it runs again.
- An endless `console.log` flood is trapped after 5.8 s when the host stops reading for 3.5 s of it,
  so a stalled host is not counted.
- One turn can push about 16 MiB of log lines (round trip about 0.8 s with the debug test host).
  Much more than that in a single turn exceeds 2 s of QuickJS time and is trapped, which is the
  intended bound.
- `alloc=200` with a 64 MiB cap gets exactly 64 MiB.
- A JS allocation bomb ends with the runtime's exit 5 at 32 and 64 MiB caps.
- Unbounded JS recursion traps `out-of-bounds` (shadow stack).
- A spinning media image gets the error result after 2.0 s, and the worker continues.
