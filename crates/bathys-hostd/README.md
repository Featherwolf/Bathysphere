<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# bathys-hostd

The Bathysphere host daemon (SPEC §4): one per user session, run by
`~/.config/systemd/user/bathysphere-hostd.service`.

```
bathys-hostd [--safe] [--foreground] [--log-level error|warn|info|debug|trace]
```

- `--safe` starts in safe mode (no plugins, no hardware writes, L2/L3 off) until a trusted client
  clears it.
- Logs go to `state/logs/hostd.log` (1 MiB, one rotation), or to stderr with `--foreground`.
- Paths follow `bathys_proto::paths` (`BATHYS_HOME=<dir>` puts everything under one directory,
  `BATHYS_PREFIX=<dir>` points at an install with `bin/bathys-sandbox` and
  `share/bathysphere/runtime.wasm`).
- It refuses to run as root. With `NOTIFY_SOCKET` set it sends `READY=1` once every service is up
  and the socket listens, and `STOPPING=1` at shutdown.

What runs inside: the plugin supervisor (one `bathys-sandbox` per active plugin, the §5.2
protocol, surfaces and delivered trees), the broker (every §5.3 method, `net.fetch` egress, host
dialogs, the media worker), the Steam service (L0 files, the L2 shim over CDP, L3 packs), the API
(unix socket, optional loopback and LAN listeners, every §8.2 op), consent and the registry (the
real installed-plugin store and TUF catalog from bathys-store), and hardware (§11 backends,
leases, confirms, rules). `ARCHITECTURE.md` describes the modules, their traits, threading,
error mapping and testing.

## Building and testing

```sh
cargo build -p bathys-hostd
cargo test  -p bathys-hostd                       # everything
cargo test  -p bathys-hostd --test smoke
cargo test  -p bathys-hostd --test e2e_plugin -- --nocapture   # with MEASURE lines
cargo clippy -p bathys-hostd --all-targets -- -D warnings
```

The runtime and sandbox tests need `cargo build -p bathys-runtime`, `cargo build -p
bathys-sandbox` and `cargo build -p bathys-runtime --target wasm32-wasip1 --profile
release-wasm`; the media worker tests also `cargo build -p bathys-media --target wasm32-wasip1
--release`. The end-to-end tests (`tests/e2e_*.rs`) build what a real install ships themselves,
with the profiles of `installer/release/artifacts.tsv` (runtime.wasm with `release-wasm`,
media.wasm with `--release`, a static musl `bathys-sandbox`;
`BATHYS_E2E_PREBUILT=1` skips that), bundle their plugins from `tests/fixtures/e2e/` with the
repository's esbuild and `@bathysphere/sdk` (run `npm ci` first), and `e2e_shim` and `steam_cdp`
use headless Chromium (`BATHYS_TEST_CHROMIUM`, default `/opt/pw-browsers/chromium`; without it
they skip, and with `BATHYS_TEST_REQUIRE_CHROMIUM=1`, as in CI, they fail). The sandbox and media
worker tests skip where neither bwrap nor Landlock works, unless `BATHYS_TEST_REQUIRE_SANDBOX=1`
(CI sets it). `e2e_daemon` starts the `bathys-hostd` binary itself; as root it drops to uid 65534
with `setpriv`.
