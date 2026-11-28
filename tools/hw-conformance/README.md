<!--
SPDX-FileCopyrightText: 2026 Featherwolf
SPDX-License-Identifier: MIT
-->

# hw-conformance

The Hw1 provider conformance suite (SPEC §10, §11). It runs a provider binary against a
fake ONEXPLAYER 3, checks the `io.github.featherwolf.Bathysphere.Hw1` contract against
`schemas/hw1.xml`, and checks the provider rules of SPEC §11.7: bounds as errors, read-back,
never PL4, drift handling, re-assertion after AC changes and resume, fan guards, the caller
checks and leases. Nothing in it runs as root, calls sudo or needs root to test.

MIT licensed, so a provider in another repository (GPL or not) can run it in CI. It is its own
Cargo workspace and is built separately from the GPL crates.

## Why Rust

- The SPEC's repository layout puts tools in Rust, and the clients it checks against
  (`bathys-system`, hostd) and the first provider (oxp3-hwd) use zbus 5; the suite speaks D-Bus
  with the same library and the same error mapping.
- Kernel semantics without root or FUSE need seccomp user notifications, `process_vm_readv`
  and descriptor injection between `fork` and `exec`. That is plain `libc` in Rust; in Python
  it would need a compiled helper anyway.
- The suite is one static-ish binary that CI can cache; Python's D-Bus bindings (PyGObject)
  differ between the distributions a provider is built on.

## Requirements

- Linux 5.14 or later (`SECCOMP_ADDFD_FLAG_SEND`), `dbus-daemon` on `PATH`.
- A normal user. The suite refuses to run as root: as root, the file modes that stand for the
  provider's grants are not enforced.
- Unprivileged user namespaces for `auth.uid0` only (the check skips without them).

## Running

```sh
cargo build --release --offline
target/release/hw-conformance --provider /path/to/oxp3-hwd
target/release/hw-conformance --list
```

| Flag | Meaning |
|---|---|
| `--provider PATH` | the provider binary (built with its test features if it needs any) |
| `--name NAME` | the provider's name for `/etc/NAME`, `/var/lib/NAME`, `/run/NAME` (default `oxp3-hw`) |
| `--kernel suite` | the suite's kernel model answers every write (default; see below) |
| `--kernel provider` | the provider emulates the kernel itself; the suite only observes |
| `--time-scale F` | passed to the provider; the suite scales its waits for the long timers |
| `--arg A` (repeated) | the provider's command line; replaces the default `--sysfs-root {root} --bus {bus} --time-scale {scale}` |
| `--restore-arg A` (repeated) | the restore command line; default `--restore-safe --sysfs-root {root}` |
| `--only PREFIX` (repeated) | run the checks whose id starts with `PREFIX` |
| `--jobs N` | scenarios in parallel (default 2) |
| `--json FILE` | write a report (`schema: bathys-hw-conformance/1`) |
| `--keep` | keep each scenario's directory (provider log, fake root, journal) |

`{root}`, `{bus}` and `{scale}` are replaced per scenario. `--time-scale` and its value are
left out when the scale is 1. Exit status: 0 when nothing failed, 1 when a check failed, 2 on
usage errors.

## What a provider must accept

Each scenario is a private directory (`/tmp/bathys-XXXXXXXX`, mode 0700) holding:

- **a fake filesystem root** passed as `--sysfs-root R`: `R/sys/...` (powercap, xe `freq0`,
  cpufreq, intel_pstate, the SoC slider, platform-profile, coretemp, the oxpec hwmon,
  `power_supply` ADP1 and BAT0, DMI), `R/proc/sys/kernel/random/boot_id`, `R/etc/NAME`
  (`limits.toml`, the kill switch `disabled`), `R/var/lib/NAME` and `R/run/NAME`. Files the
  provider's package grants are mode 0664, everything else 0444, so an unauthorized write fails
  with EACCES as it would for the provider's system user;
- **a private system bus** (its own `dbus-daemon`, EXTERNAL authentication, permissive policy)
  passed as `--bus ADDRESS`. `DBUS_SYSTEM_BUS_ADDRESS` and `DBUS_SESSION_BUS_ADDRESS` are
  removed from the provider's environment;
- **the fake system services** on that bus: logind (seat0, sessions, users, `Inhibit`,
  `PrepareForSleep`), power-profiles-daemon or tuned-ppd, PowerStation and systemd's
  `ListUnits` (hhd);
- **two clients** playing hostd and steamos-manager's relay;
- **`NOTIFY_SOCKET` and `WATCHDOG_USEC=5000000`** for the watchdog checks (the suite plays
  systemd).

The restore command (`--restore-safe`) runs without a bus and must only write fan auto and
charge behaviour auto. AC changes are made by rewriting `ADP1/online` (and the firmware's MMIO
limits) in place: there is no uevent, so the provider has to poll the file.

## Kernel modes

`--kernel suite` (the default) starts the provider under a seccomp filter (installed with
`PR_SET_NO_NEW_PRIVS`, unprivileged) that turns its writes and its opens for writing into user
notifications. For a file under the fake root, the suite applies the Linux store semantics
(`src/kernel.rs` lists them per attribute, from v7.3 and v7.4-rc4) and answers with the byte
count or the errno the kernel would return, including EAGAIN from the GT, a locked RAPL
constraint, truncation to the 1/8 W power unit and the EC's 0..184 fan scale. Opens of files the
package never grants (PL4, `no_turbo`, new files) are refused with EACCES and recorded as
violations. Writes elsewhere (logs, sockets, the provider's state) continue untouched. The
provider needs no test build.

`--kernel provider` is for a provider whose `--sysfs-root` switches on its own emulation in a
test build (oxp3-hwd with `--features test-sysfs`). Every write continues, is journaled and
replayed against the safety invariants afterwards; faults are mirrored into
`R/.kernel/rules.json` in oxp3-hw's emulator format; checks that need the suite's model (exact
EAGAIN counts, read-back tolerance, write order) say so in a note and skip that part.

oxp3-hwd's test build can run in both modes. For `--kernel suite`, turn its own emulation off
in the provider and in the restore command:

```sh
hw-conformance --provider oxp3-hwd --kernel suite \
  --arg --sysfs-root --arg '{root}' --arg --bus --arg '{bus}' --arg --no-emulation \
  --restore-arg --restore-safe --restore-arg --sysfs-root --restore-arg '{root}' --restore-arg --no-emulation
```

Slow embedded-controller reads (`TreeOpts::slow_ec_reads_ms`, used by `fan.read-flood`): in
`--kernel suite` the filter also traps opens for reading, and the supervisor holds an open of an
EC attribute (`pwm1_enable`, `pwm1`, `fan1_input`, `charge_behaviour`,
`charge_control_end_threshold`) for that long, one at a time, as the kernel's EC lock does. In
`--kernel provider` the delay is mirrored into `R/.kernel/slow.json` for oxp3-hw's emulator.

In both modes the journal of every write is replayed after each check: no 0 W, no limit
outside the envelope, PL2 ≥ PL1 after every write, the charge threshold in range, the fan duty,
no charge behaviour that was never offered.

## Checks

`hw-conformance --list` prints all 54. Grouped:

- **contract**: identity (ApiVersion, names, semver), introspection equal to `schemas/hw1.xml`
  (60 members, argument directions, types, access, `const`), the four steamos-manager remote
  names answering at `/`, knobs and `Describe`, the DMI gate.
- **bounds and fuzzing**: out-of-range and unknown arguments are `InvalidArgs` and write
  nothing; seeded random D-Bus calls; malformed `limits.toml`.
- **RAPL**: both package zones, MMIO first, PL2 raised first, read-back with 250 mW tolerance,
  `Locked`, boost modes.
- **GPU, CPU, SoC**: manual and auto levels, the auto range held while manual, EAGAIN retries,
  the power profile, EPP (Busy under the performance governor and while PPD or tuned-ppd owns
  PowerProfiles), CPU limits with the no_turbo read-back, the slider's write order.
- **leases and rates**: Busy `lease:<name>`, Release, TakeControl, the end of the holder's
  connection, per-knob coalescing and the per-sender limit.
- **drift**: re-assertion after AC changes and resume, a lower value from another writer is
  never fought.
- **fan**: modes and the sleep inhibitor, 90 °C and the cooldown, sleep, SIGTERM, an unreadable
  sensor, the watchdog, `--restore-safe`.
- **auth**: every setter refuses a caller who is not seat0's active local user, checked on every
  call; remote, greeter, inactive and missing sessions; uid 0 (in an unprivileged user
  namespace, where the bus daemon, the provider and the caller are all uid 0; a provider that
  refuses to start as uid 0 makes this check skip, so give it a test-build switch for that).
- **co-writers and admin**: PowerStation and hhd make power knobs Busy, the kill switch, the
  admin AC limit and its cap, the charge limit and behaviour.
- **hostile local user** (`src/checks/hostile.rs`):
  - `auth.forged-signals`: PrepareForSleep and NameOwnerChanged sent by another connection,
    unicast to the provider or broadcast, change nothing;
  - `fan.sleep-race`: SetFanMode between PrepareForSleep(true) and (false) never leaves the fan
    manual;
  - `fan.unheld-at-start`: a manual fan or a charging pause that nobody holds is back to auto
    after start;
  - `fan.read-flood`: 150 connections reading slow EC attributes never stop WATCHDOG=1 for more
    than 2.5 s;
  - `rapl.pl2-not-taken`: PL1 is never raised above a PL2 that did not take;
  - `rapl.register-envelope`: a register PL1 above the envelope never pulls PL2 above 52 W.

## Limits of a fake

The model is the kernel's code, not the device. What only a device shows: whether the EC keeps
a written fan duty under thermal load, the firmware's own AC and resume rewrites of the limits,
the real GT reset window behind EAGAIN, PL1 above the device's sustained cap, and the udev and
tmpfiles grants of the provider's package (here they are file modes).

## Sensitivity

Scratch mutants of oxp3-hwd (built with its emulation off, run with `--kernel suite`) are each
caught: no EAGAIN retries (`gpu.eagain`), the seat0 user check skipped (`auth.wrong-uid`,
`auth.not-cached`), no fan revert before sleep (`fan.sleep`), uid-0 callers accepted
(`auth.uid0`). The supervisor test covers PL4, `no_turbo` and new files.

The hostile checks were each run against a scratch mutant of oxp3-hwd that reverts one fix, in
both kernel modes where it applies, and each one failed:
- the match-rule sleep stream that accepts any sender (`auth.forged-signals`);
- no sleep flag (`fan.sleep-race`);
- no reset at start (`fan.unheld-at-start`);
- no read gate (`fan.read-flood`: 8 s without a ping);
- no per-zone check of the observed PL2 (`rapl.pl2-not-taken`);
- PL2 derived from register PL1 (`rapl.register-envelope`).

## Tests

`cargo test --offline` runs the kernel model's unit tests and the supervisor against `sh` and
`dd` (kernel errnos through a real shell, writes outside the root untouched, never-granted files
refused).
