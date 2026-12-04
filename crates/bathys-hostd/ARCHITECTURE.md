<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# bathys-hostd architecture

`bathys-hostd` is the host daemon of SPEC §4: plugin lifecycle and sandboxes, the broker, the
API server, consent, settings, the shim link and hardware. This document is the map of the
crate: who owns what, how the modules reach each other, and how it is tested. The contract is
`docs/spec/SPEC.md` v1.1; the shared wire types are `bathys-proto`; this crate never redefines a
wire type.

Read in this order: this file, then `src/lib.rs` (`Services`, `Component`, start order), then
`src/ctx.rs` and `src/types.rs`, then a module's `mod.rs` (its contract) and the `mod.rs` of
every module it calls.

## 1. Ownership

The crate was built by five module engineers in parallel on the architect's skeleton and then
integrated; the integrator now owns all of it. The module split below still decides where code
goes and which trait is the contract between two modules.

| Owner | Paths | What |
|---|---|---|
| architect | `src/main.rs`, `src/lib.rs`, `src/config.rs`, `src/ctx.rs`, `src/ctx/**`, `src/types.rs`, `src/events.rs`, `src/clients.rs`, `src/launcher.rs`, `src/runs.rs`, `src/testing.rs`, `src/util/**`, `tests/harness/**`, `tests/smoke.rs`, `tests/host.rs`, `tests/launcher.rs`, this file, `rustfmt.toml` | context, shared types, event bus, connection registry, runtime launch, safe mode, test harness |
| M1 supervisor | `src/supervisor/**` | lifecycle, sandboxes, §5.2 protocol driver, surfaces, modals, delivered trees, logs, event delivery |
| M2 broker | `src/broker/**` | broker dispatcher, core methods (`plugin.*`, `settings.get`, `events.subscribe`, `storage.*`, `secrets.*`, `fs.*` of `files/`, `net.fetch`, `toasts.show`, `clipboard.write`, `ui.*`), host dialogs, plugin media (media worker, remote images, media cache) |
| M3 steam | `src/steam/**` | `steam.*`, `fs.home.*`, `fs.system.*`, `session.env.read`, `systemd.user.units`; Steam context and events; launch options; game files; artwork; restart rule; shim link (CDP), L3 |
| M4 api, consent, registry | `src/api/**`, `src/consent/**`, `src/registry/**` | HTTP + WebSocket servers, every §8.2 op and push, static files and media serving, consent, install/update/rollback/uninstall/revocation, store backend use, health aggregation, remote pairing, safe-mode op, overlay process and chord, doctor ops |
| M5 hardware | `src/hardware/**` | §11 knobs, backends, leases, Steam-owned knobs, confirms, rules, read-back, `system.*` and `display.look.*` methods, hardware ops and health |

Three items the original brief did not place, assigned here: **delivered trees** (§6.2 `date` /
`number` formatting with ICU4X, `data:` → `data-sha256:`, the richText sanitiser, secret values
removed for shim-l3, error cards) go to **M1**, which keeps the delivered trees per instance
anyway (handler, setting and link checks need them); the **media service** (`broker/media.rs`)
goes to **M2**, because remote images share `net.fetch`'s egress code; `display.look.*` goes to
**M5** (gamescope through bathys-system); `fs.system.*` goes to **M3** (the same `openat2`
helper as `fs.home.*`).

`src/registry/store.rs` is a **cross-crate contract** with bathys-store: changes need the
bathys-store engineer and the integrator. Production uses `registry::real_store::RealStore`
(bathys-store's TUF client, strict `.bpk` reader and installed-plugin store); tests use
`registry::fake_store::FakeStore` (unpacked package directories); `UnlinkedStore` is only the
fail-closed fallback when the installed store cannot be opened.

### File layout

| Module | Files |
|---|---|
| M1 supervisor | `mod.rs` (trait, `SupervisorConfig {launcher, memory_limit_mb, timing: Timing, time_zone, user, home}`), `basic.rs` (the service), `lifecycle.rs` (lazy start, idle stop, backoff 1/5/30 s, suspension after 5 crashes in 10 min or a backend over its quota, `stop_plugin`), `run.rs` (§5.2 driver: init/ready/activate/shutdown, calls, invokes and their timeouts, timers, logs, trees, late replies; a `backend.call` the broker admitted goes to the backend), `backend.rs` (§5.5: a Python backend beside its runtime, `init`/`ready`/`shutdown`, `decky.call` and its parts sent on at the runtime's pace, `emit` as `backend.event`, its broker calls, stderr, the quota check), `surfaces.rs` (instances shared by key, modals `m:<n>`, tree push rate limits, focus re-render, dialog targets), `deliver.rs` (delivered trees, error and status cards), `format.rs` (ICU4X `date`/`number`), `richtext.rs` (HTML/BBCode/Markdown sanitiser), `logs.rs` (per-plugin ring + rotating file, 50 lines/s) |
| M2 broker | `mod.rs` (dispatcher, `BrokerConfig {egress, clipboard, steam_urls, media}`), `limits.rs` (token bucket, per-method windows, in-flight, activations), `storage.rs`, `secrets.rs` (XChaCha20-Poly1305), `confine.rs` + `fs.rs` (`openat2` beneath `files/`), `assets.rs`, `net.rs` + `net/{addr,http1,decode}.rs` (§5.4 egress, shared with media), `toasts.rs`, `clipboard.rs` (X11 owner on gamescope's Xwayland), `ui.rs` (`ui.*`, the dialog service, the `ui.openUrl` sheet), `media.rs` (the media worker client, remote images, media cache), `settings.rs`, `test_support.rs` |
| M3 steam | `mod.rs` (trait, `SteamConfig`), `service.rs` (the service: routed methods, context and events, restart, health), `apps.rs`, `artwork.rs`, `callable.rs` (`steam.call`/`steam.store.get`), `cdp.rs` (Runtime-only injection, binding and nonce, reloads, crash breaker), `context.rs` (running set, focus ctx, gamescope focus), `files.rs` + `pe.rs` (game files), `flag.rs` (debug flag), `l3.rs` (anchor packs, shim-l3), `launchopts.rs`, `listener.rs` (DevTools listener owner), `restart.rs`, `session.rs` (user manager), `shim.rs` (`ShimLink`) |
| M4 api | `mod.rs` (trait, `ApiConfig {socket_path, loopback_addr, lan_addr, overlay, doctor}`), `server.rs` + `session.rs` (unix socket, WebSocket sessions), `http.rs` + `statics.rs` (web UI, `/plugin-assets/`, `/media/`), `tcp.rs` + `tls.rs` + `auth.rs` (loopback and LAN listeners, per-peer unauthenticated limits, header timeout, tokens, Host/Origin), `pairing.rs` (§8.5), `ops.rs` (every §8.2 op), `pushes.rs`, `overlay.rs` (overlay process and chord), `doctor.rs` |
| M4 consent, registry | `consent/mod.rs` (requests, 1 s input delay, 15 min expiry); `registry/{basic,lifecycle,catalog,data}.rs` (read side, enable/disable/uninstall/rollback, install/update/catalog/revocation, data removal), `store.rs` (contract), `real_store.rs`, `fake_store.rs` |
| M5 hardware | `mod.rs` (trait, `HardwareConfig {backends, fs_root, home, timing}`), `service.rs`, `backends.rs` (steamos-manager, remotes, PPD, Hw1 provider, revocations), `knobs.rs`, `leases.rs`, `confirm.rs`, `methods.rs` (`system.*`, `display.look.*`), `rules.rs` (§11.8), `looks.rs`, `conflicts.rs`, `sysfs.rs` (sensors), `report.rs` (health, `hardware.state`), `store.rs` (`hardware.json`), `tests.rs` |

### Rules

- **Traits** live in each module's `mod.rs`; a module may add methods (with a default body when
  others implement the trait) and types. A signature change updates every caller in the same
  change.
- **Config:** each module owns its `…Config` type with `production(&Paths)` and `fake(&Paths)`.
- **Cargo.toml** keeps one dependency group per module, sorted; keep the file valid at every
  moment (the workspace is shared). Versions follow `Cargo.lock` for crates already in the
  workspace.
- **Tests:** files under `tests/` are named after their module (`tests/supervisor_*.rs`,
  `tests/broker_*.rs`, …) or `tests/e2e_*.rs`; adjust the harness through
  `HarnessBuilder::configure` rather than special-casing it.
- **Build only this crate:** `cargo build -p bathys-hostd`, `cargo test -p bathys-hostd`,
  `cargo clippy -p bathys-hostd --all-targets -- -D warnings`, `cargo fmt -p bathys-hostd`.
  Never `cargo clean` or a workspace-wide `cargo update`. "Blocking waiting for file lock" means
  another build is running: wait.
- Every file starts with `// SPDX-License-Identifier: GPL-2.0-or-later` (Markdown: the HTML
  comment form). No AI attribution.

## 2. Process and threading

- One tokio multi-thread runtime (`main.rs`). Everything is async except:
  - **sandbox spawning**, which runs on one dedicated, long-lived thread inside
    `launcher::SandboxLauncher` (bwrap's `--die-with-parent` and `PR_SET_PDEATHSIG` fire when
    the *spawning thread* exits, so spawns must never run on tokio's blocking pool, whose threads
    exit when idle);
  - blocking waits on child processes and pipe I/O of `RuntimeProcess` (std handles): wrap them
    with `tokio::process::ChildStdin::from_std` and friends, or drive them from
    `spawn_blocking` / dedicated threads (M1's choice);
  - short synchronous file writes of hostd's own small files (`state.json`, `runs.json`,
    sidecars), which are allowed on runtime threads: they are rare and small.
- **Locks:** `std::sync::Mutex`/`RwLock` for short critical sections; never hold one across an
  `.await`; never call another service while holding your own lock if that service could call
  back. `StateStore::update` holds its lock for the write: keep the closure short and never call
  back into the store from it.
- **Time:** monotonic time (timeouts, backoff, rate limits, debounces, idle stop) is always
  `tokio::time`; tests pause and advance it (`#[tokio::test(start_paused = true)]`). Wall-clock
  time (Unix ms in results and files) is always `ctx.now_ms()` (`ctx::Clock`; `FakeClock` in
  tests), never `SystemTime::now()`.
- **Randomness:** only `util::random` (OS CSPRNG): tokens, dialog and consent ids, CDP binding
  names and nonces, pairing codes, the rollout seed.
- The `HostCtx` ↔ `Services` reference cycle is intentional: both live for the process (one host
  per process in production). Tests leak one small context per host.

## 3. Start and shutdown

`Host::start(HostConfig)`:

1. refuse uid 0 unless `allow_root` (tests in root containers) — §1 "No root";
2. `runs::record_start`: append the start to `state/runs.json`, decide safe mode (`--safe`,
   `state/safe-mode`, or 3 unclean exits within 5 minutes) and make it sticky by writing
   `state/safe-mode` (cleared only by `safemode.set {on: false}`);
3. `HostCtx::open`: data, state, cache, run and log directories (0700, owned by the uid; a symlink
   or a foreign owner fails closed), `state.json` (fresh → defaults and a new rollout seed;
   corrupt → moved aside, defaults, which grant and enable nothing), the gamescope environment;
4. `Services::build` (each module's `build(ctx, config)`), `ctx.set_services`;
5. `Component::start` in order **registry, hardware, steam, broker, supervisor, api** — the
   socket comes last, so when `main` sends `READY=1` every service is up. A start error stops
   the components already started (reverse order) and fails `Host::start`;
6. the gamescope-environment watcher (every 2 s, §2).

`HostHandle::shutdown()` (SIGTERM/SIGINT in `main`, or any `ctx.request_shutdown`): every
component's `shutdown` in reverse order (api first: no new requests; supervisor next: sandboxes
stopped; hardware after: leases released and knobs restored), then a clean exit in `runs.json`.
`ShutdownReason::Restart` (from `safemode.set`) makes `main` re-execute the binary;
`ShutdownReason::Fatal` exits 1 (systemd restarts it; it counts towards the crash loop).

## 4. Shared context (`HostCtx`, `src/ctx.rs`)

| Call | What |
|---|---|
| `paths()`, `uid()` | §2 paths (`BATHYS_HOME` in tests), hostd's uid |
| `now_ms()`, `clock()` | wall clock |
| `state()` | `state.json`: `snapshot()`, `read(|doc| …)`, `update(|doc| …)` (atomic, transactional). `StateDoc.file` is proto `StateFile` (settings, enabled, granted, consented, openUrl approvals, Home appid); `StateDoc.ext` is hostd's (`pluginSettings`, `hardwareConfirms`, `suspended`, `shimCallsSuspended`) |
| `settings()`, `set_setting(key, value)` | host settings (§4); `set_setting` validates (`HostSettings::set`), persists and emits `SettingChanged` per changed key; access is the caller's (`api::check_access`) |
| `plugin_settings(&manifest)`, `set_plugin_setting(&manifest, key, value)` | plugin setting values with defaults; set validates, persists, emits `PluginSettingChanged` |
| `layer_health()`, `set_layer_health(layer, h)`, `watch_layers()` | `health.layers`; M3 reports L2/L3; a switched-off layer always reads `off` |
| `layer_switched_on(layer)`, `layers_for(declared)` | effective switches (safe mode turns L2/L3 off) and the `init.layers` / `plugin.info.layers` flags |
| `safe_mode()` | this run's safe mode (§4: no plugins start, no hardware writes, L2/L3 off) |
| `gamescope_env()` | `DISPLAY`, `GAMESCOPE_WAYLAND_DISPLAY`, `XAUTHORITY` only (§2) |
| `emit(e)`, `subscribe(name)`, `bus()` | the event bus |
| `set_host_ui(source, shown)`, `host_ui_shown()` | host UI over the game, one flag per `events::HostUiSource` (Home focused, overlay shown, consent pending, dialog open); emits `HostUiShown` only when the aggregate changes |
| `clients()` | the connection registry (`ClientHub`) |
| `svc()` | the service table |
| `request_shutdown(r)`, `shutdown_requested().await` | shutdown |

Files and who writes them:

| File | Writer |
|---|---|
| `state/state.json` | only through `ctx.state()` / `ctx.set_*` |
| `state/runs.json`, `state/safe-mode` | `runs.rs` (and M4's `safemode.set` via `runs::write_safe_mode_file` / `clear_safe_mode_file`) |
| `state/hardware.json` | M5 (rules per plugin, restore records) |
| `state/remote-devices.json` | M4 `api::pairing` (paired devices, tokens as SHA-256 only, 0600) |
| `state/remote-cert.pem`, `state/remote-key.pem` | M4 `api::tls` (the LAN port's P-256 certificate, 0600) |
| `run/looks/` | M5 (re-serialised `.cube` copies, 0600 in a 0700 directory) |
| `state/logs/hostd.log` | `main.rs` (`util::logfile::RotatingFile`, 1 MiB + one rotation) |
| `state/logs/<id>.log` | M1 (same writer) |
| `state/secrets.key`, `data/plugin-data/<id>/` | M2 (M4 deletes on purge / source switch) |
| `data/plugins/` | the store backend only |
| `cache/media/<id>/` | M2 (M4 deletes on uninstall) |
| `cache/modules/` | the sandbox launcher (precompiled runtime.wasm) |
| `run/hostd.sock`, `run/token` | M4 (the token is written after the socket is bound and removed at shutdown) |
| `state/tuf/` | the store backend |
| `state/install-manifest.json` | M3 (debug flag) and M4 (Home shortcut) append |
| `state/steam/` | bathys-steam (artwork ledger, flag record) through M3 |

Helpers every module uses: `util::fs::write_atomic` (temp + fsync + rename + dir fsync, never
follows a planted symlink), `util::fs::ensure_private_dir`, `util::fs::read_limited` (bounded
reads of hostd's own files), `util::random`, `util::logfile::RotatingFile`.

## 5. Services and traits

All cross-module calls go through `ctx.svc()` (`Services` in `src/lib.rs`). Each trait has
`Component` (`start`, `shutdown`) as a supertrait except `Dialogs` and `Media`, which belong to
the broker component. Full method docs (inputs, outputs, errors, SPEC sections) are on the traits.

| Trait (owner) | Methods | Called by |
|---|---|---|
| `registry::Registry` (M4) | read side `list`, `get`, `runnable(id) -> Arc<PluginCtx>` (`EPERM` in safe mode), `reload`; ops `enable`, `disable`, `uninstall`, `rollback`, `install_start`, `consent_answer`, `consent_pending`, `consent_icon`, `update_check`, `update_apply`, `catalog`, `search` | M1 (start a sandbox), M2/M3/M5 (plugin lookups), M4 ops |
| `registry::StoreBackend` (bathys-store via `RealStore`; `FakeStore` in tests; `UnlinkedStore` as the fail-closed fallback) | `refresh`, `cached`, `download`, `open_file`, `discard`, `install`, `set_current`, `installed`, `remove_version`, `remove_plugin`; defaults `staged_file`, `configure` | M4 only |
| `supervisor::Supervisor` (M1) | renderer ops `open_surface`, `close_surface`, `ui_event`, `ui_setting`, `link_open`, `run_command`, `run_menu`; `deliver_event`; `is_open`, `has_open_surface`, `has_home_or_overlay_surface`, `dialog_target`, `refresh`, `open_modal`, `close_modal`, `set_subscriptions`; `status`, `logs`, `last_isolation`, `kernel`, `delivered_media`, `delivered_data_url`; `stop_plugin`, `clear_suspension` | M4 ops, M3 shim renderer ops, M2 `ui.*` and `events.subscribe`, M5 open-surface checks and confirm targets, M2 media checks |
| `broker::Broker` (M2) | `call(call_ctx, method, p)`, `record_activation`, `open_link`, `run_ended`, `note_host_copy` | M1 (every runtime `call`, activations, run end) |
| `broker::Dialogs` (M2) | `show(target, DialogOpenPush) -> Option<bool>`, `answer(from, params)`, `has_open`, `close_for_plugin` | M2 `ui.*`, M5 hardware confirms, M3 restart dialog, M4 `dialog.answer`, M1 timeouts/idle |
| `broker::Media` (M2) | `plugin_image(plugin, reference)`, `reencode(bytes, want)` | M4 `/plugin-assets/`, `/media/`; M3 `media.get`, artwork |
| `steam::SteamService` (M3) | `call`, `focus_ctx`, `app_ctx`, `running_apps`, `locale`, `note_home_appid`, `restart_steam`, `health`, `open_steam_url` | M2 (routed methods, the `ui.openUrl` sheet's `steam://openurl/`), M1 (ctx, init locale, running apps), M4 (`hello`, `steam.restart`, health) |
| `steam::shim::ShimLink` (M3-internal) | `connected`, `contract`, `request`, `push`, `cdp_health` | M3 only |
| `hardware::Hardware` (M5) | `call`, `state`, `release`, `take_control`, `move_lease`, `reset_confirm`, `plugin_deactivated`, `health`, `consent_envelope`, `set_provider_revocations` | M2 (routed methods), M4 ops/consent/health, M4 and M1 on deactivation, M4 after each catalog refresh (§9.1 `providers`) |
| `api::ApiServer` (M4) | `socket_path`, `tcp_bound`, `loopback_addr`, `lan_addr` | `lib.rs`, health, tests |

Broker routing (`broker::route`): `steam.*`, `fs.home.*`, `fs.system.*`, `session.env.read`,
`systemd.user.units` → M3; `system.*`, `display.look.*` → M5; everything else → M2. The
dispatcher authorizes (`caps::authorize`) and normalizes params (`normalize_params`) **before**
routing, so M3 and M5 receive only authorized, canonical params; per-method rate, in-flight and
activation rules are the dispatcher's too.

Shared types (`src/types.rs`): `PluginCtx` (manifest, granted ∩ requested, declared layers,
package dir, source), `CallCtx` (plugin, run, call id), `RunId`, `ConnId`, `Endpoint`,
`ClientInfo` (+ `renderer()`, `is_trusted()`, `is_home_or_overlay()`, `is_shim()`),
`Renderer`, `SurfaceRef` (plugin, surface, id, inst?), `SurfaceKey` (instance key),
`RuntimeStatus`, `DeactivateReason`, `Locale`, plus re-exports of the proto types.

### Commands are calls, notifications are events

When ordering or an answer matters, call the trait: the registry calls
`supervisor.stop_plugin(...)` and then `hardware.plugin_deactivated(...)` on disable,
uninstall, revocation or replacement, so a lease can never outlive its plugin even if a bus
subscriber lags. Everything else that only reacts uses the bus.

## 6. Event bus (`src/events.rs`)

`tokio::sync::broadcast`, capacity 1024. `ctx.emit(e)` never blocks. A subscriber that lags gets
`Received::Lagged` (logged at error) and must re-read the state it caches.

| Event | Producer | Consumers |
|---|---|---|
| `SettingChanged {key}` | ctx | M3 (`layers.*`), M4 (`web.*`, `remote.*`, `overlay.chord`), M1 (layer flags) |
| `PluginSettingChanged {plugin, key, value, settings}` | ctx | M1 (`settings.changed` invoke), M2 (`when` toggles) |
| `PluginsChanged` | M4 registry | M4 (`plugins.changed` push), M3 (`l3.mounts`), M1 |
| `PluginStateChanged {plugin}` | M1 | M4 (`plugins.changed`) |
| `PluginDeactivated {plugin, reason}` | M4, M1 (crash suspension) | M5 (looks), M2 (dialogs, activations), M3 |
| `ShimCallsSuspended {plugin}` | M3 | M4 |
| `Plugin(HostEvent)` | M3 (app, route, running), M5 (battery, power, logind, hardware), M4 (overlay shown/hidden) | M1 (delivery), M5 (rules) |
| `RunningApps {appids}`, `FocusChanged {ctx}`, `SteamSuspended {suspended}` | M3 | M1, M5; M4 (`health.changed` for `focusAppid`) |
| `HostUiShown {shown}` | `ctx.set_host_ui` only: the aggregate of M3 (Home focused, from gamescope's focused app), M4 (overlay shown, consent pending) and M2 (a dialog open) | M5 (suspend looks) |
| `ConnectionClosed {conn}` | `ClientHub` | M1 (close instances), M2 (cancel dialogs) |
| `HardwareStateChanged {knob}` | M5 | M4 (`hardware.changed` push) |
| `HealthChanged` | anyone (M2 when the media worker's state changes) | M4 (`health.changed` push) |
| `ConsentResolved {consent_id, accepted}` | M4 registry (answered, or withdrawn: replaced, expired, uninstalled, revoked) | M4 (`consent.resolved` push to trusted clients and the creating connection) |

Events carry ids and small values only — never broker params, results, tree contents or
secrets.

## 7. Connections and pushes (`src/clients.rs`)

`ClientHub` is the registry of everything that receives pushes. M4 registers each WebSocket at
accept with its `Endpoint` and initial class and a bounded-queue `ClientSink`; `hello` sets the
kind and final class (`cli`, `overlay`, `home` on the unix socket become trusted). M3 registers
each shim injection (`Endpoint::Shim`, class `None`) with a sink that sends over CDP. Pushes:
`broadcast(push)` goes to every connection that said hello and may receive it by class
(`consent.request` and `doctor.progress` to trusted clients only; nothing to unpaired LAN
connections; never the shim); `send(conn, push)` targets one connection (trees, modals,
dialogs). A sink that refuses (closed or full) is unregistered, which emits `ConnectionClosed`.

## 8. Main flows

- **Runtime call:** sandbox stdout line → M1 decodes strictly (violation = crash) → builds a
  `CallCtx` → `broker.call` → dispatcher: authorize, normalize, limits, activation, route → M2
  family file / `steam.call` / `hardware.call` → result line to the sandbox. Debug log
  `{method, plugin, ms, code}` only.
- **surface.open:** client → M4 `dispatch` (hello, access, params) → `supervisor.open_surface(conn,
  …)` → `registry.runnable` → launcher → `init`/`ready`/`activate` → `render` → validate → deliver →
  result; later trees are pushed with `clients().send` to each connection showing the instance.
- **ui.event:** M4 → M1 (connection-bound check, handler in delivered tree) →
  `broker.record_activation` → invoke `ui.event`.
- **Host dialog:** plugin `ui.confirm` → M2 → `supervisor.dialog_target` → `dialogs.show` →
  `dialog.open` push → client `dialog.answer` → M4 → `dialogs.answer` (connection-bound) → result.
- **Hardware set with confirm:** `system.fan.set` → M2 dispatcher → M5 → open-surface check →
  lease check → confirm needed? → `dialog_target(HomeOrOverlay)` → `dialogs.show(kind:
  hardware)` → backend write → read-back within 1 s → result; `HardwareStateChanged`.
- **Install (local):** trusted client `install.start {source: "file"}` (developer mode) → M4 →
  `store.open_file` → `ConsentRequest::new` (+ `hardware.consent_envelope`, `consent::prompt`) → `consent.request`
  push → trusted `consent.answer` → `store.install` → grants and enabled set via `ctx.state()`
  → `store.set_current` → `registry.reload` → `PluginsChanged`.
- **Event delivery:** M3/M5 `emit(Event::Plugin(..))` → M1 filters by effective set and
  permission, starts stopped sandboxes for manifest events, invokes `event`.

## 9. Error mapping

Every result that reaches a plugin or an API client is `RpcResult<T>` = `Result<T,
bathys_proto::rpc::RpcError>` (a §5.2 `ErrorCode` + message). Map library errors with
`types::IntoRpc` / `.rpc()`, never ad hoc:

| Source | Mapping |
|---|---|
| `std::io::Error` | NotFound → `ENOENT`, PermissionDenied → `EPERM`, StorageFull/QuotaExceeded/FileTooLarge → `EQUOTA`, TimedOut → `ETIMEDOUT`, InvalidInput → `EINVAL`, else `EINTERNAL` (a missing *backend* is `ENOTSUP`: map it yourself before) |
| `bathys_steam::Error`, `bathys_system::Error` | their own `code()` |
| `bathys_sandbox::SpawnError` | `FailClosed` → `ENOTSUP`, else `EINTERNAL` |
| `registry::StoreError` | NoCatalog → `ENOTSUP`, Network → `ENET`, Verification → `EPERM`, InvalidPackage/Incompatible → `EINVAL`, NotFound → `ENOENT`, Busy → `EBUSY`, Io → `EINTERNAL` |
| `HostSettings::set` errors | `EINVAL` |
| `caps::Denied` | its `code()` (`EINVAL` unknown, `EPERM` not granted / layer) |
| Hw1 D-Bus errors | §11.5 table (bathys-system maps them) |
| plugin handler errors | `ErrorCode::for_plugin_error` (M1) |

`types::not_supported(what)` (`ENOTSUP`) and `types::internal(msg)` (`EINTERNAL`) are the
helpers. Messages never contain broker params, results, secret values or tree contents (§4).
Fail closed everywhere: a check that cannot run refuses.

## 10. API rules

- `hostd.sock`: 0600 in the 0700 run directory; a stale socket of ours is replaced, a live one
  (another hostd) or any other file refuses to start; peer credentials must equal hostd's uid.
- `hello` first: any other op before it is `EPERM` (except `remote.pair.complete` on an unpaired
  LAN connection); a second `hello` is `EINVAL`. Then `api::check_access`, then strict params,
  then the handler. A frame with an unreadable envelope but a readable `id` gets `EINVAL`; one
  without an id, or a binary frame, ends the session. At most 32 requests in flight and 512
  queued outbound messages per connection.
- TCP: at most 64 connections per listener. Unpaired LAN WebSocket sessions (no credential;
  only `remote.pair.complete`) get at most 4 of those (`api::server::MAX_UNPAIRED_SESSIONS`,
  more is 503) and are closed after 2 minutes (`ApiConfig::unpaired_session_ttl`, a pairing
  code's lifetime), so nobody on the LAN can hold the port against paired phones.
- `hello` names a client kind; only the unix socket makes it trusted, and `ClientInfo::renderer`
  reports Home or the overlay only for trusted connections: a TCP or LAN client that says
  `home` or `overlay` draws as the web UI (no `steam://openurl/` hand-off, no remembered
  approvals, no hardware confirms).
- Every §8.2 op has its handler (M4 `api/ops.rs`); TCP listeners, static files, assets, media,
  pairing and the overlay are M4's (§8.1, §8.5; see the `api` module docs).

## 11. Testing

| Level | Where | How |
|---|---|---|
| unit, any module | `#[cfg(test)]` in your files | `testing::ctx(dir)` / `testing::ctx_with(dir, |ctx, svc| svc.steam = Arc::new(MyFake))` builds a context with every service from `HostConfig::fake` and lets you swap the ones you fake; `testing::call_ctx(manifest_json, &granted)` builds a broker call context |
| integration | `tests/<module>_*.rs` with `mod harness;` | `HarnessBuilder::new()` (+ `.native_runtime()`, `.sandbox()` or `.backends()` (the sandbox with Python backends: `BATHYS_PYTHON`, else `python3` from `PATH`, the repository's bridge, `harness::TestScope`), `.fake_steam()`, `.safe_mode()`, `.configure(|cfg| …)`) `.start().await`; `h.connect(ClientKind::Home)` gives a §8.2 client over the real unix socket (`request`, `next_push`, `push_named`); `h.write_plugin(name, &manifest, main_js, extra)` + `h.install_dir(dir)` installs a package directory with grants (no consent UI); `h.stop()` + `HarnessBuilder::reuse(root)` restarts on the same home; `harness::PrivateBus` for D-Bus fakes; `.sandbox()` shares one precompiled-module cache (`harness::shared_module_cache`) |
| runtime | `tests/launcher.rs` | the native runtime and the real sandbox complete `init`/`ready`/`shutdown` |
| end to end | `tests/e2e_*.rs` with `mod e2e_support;` | plugins from `tests/fixtures/e2e/` built with the SDK and esbuild (a fork with `bathys-plugin build --decky`), packed by bathys-store; `e2e_support::host` is the harness with the real store, the real sandbox and production consent and supervisor timings (`e2e_plugin`, `e2e_hostile`, `e2e_shim` with `tests/cdp_support` and headless Chromium), `e2e_support::backend_host` the same with Python backends (`e2e_decky`); `e2e_daemon` runs the `bathys-hostd` binary from a temporary `$prefix` as an unprivileged uid with an independent Python client. `MEASURE` lines (and `<target>/tmp/e2e-measurements.txt`) record timings and memory |

Unit-test contexts: `testing::ctx`, `testing::ctx_with`, `testing::safe_ctx` (safe mode),
`testing::ctx_full(dir, safe, edit)` and `testing::bare_ctx(dir, safe)` (no services wired, for
a module that builds its own).

Fakes per module: M1 the launchers (`NativeLauncher`, `SandboxLauncher` with `NoScope`, or a
scripted launcher of your own); M2 a temp `BATHYS_HOME`, a local TLS server and an injected
resolver for `net.fetch`; M3 `FakeSteam` (bathys-steam's synthetic fixture home), an empty
`<root>/proc`, a `ShimLink` fake, bathys-steam's CDP fakes; M4 `FakeStore` (unpacked package
directories), the harness client; M5 bathys-system's in-memory fakes (`HardwareBackends::Fake`)
and `bus_fakes` on a `PrivateBus` (`HardwareBackends::Buses`).

Build outputs the runtime tests need: `cargo build -p bathys-runtime` (native runtime),
`cargo build -p bathys-sandbox`, and `cargo build -p bathys-runtime --target wasm32-wasip1
--profile release-wasm` (runtime.wasm); override with `BATHYS_TEST_RUNTIME_BIN`,
`BATHYS_TEST_SANDBOX`, `BATHYS_TEST_RUNTIME_WASM`; the media worker tests also `cargo build -p
bathys-media --target wasm32-wasip1 --release` (`BATHYS_TEST_MEDIA_WASM`). The e2e tests build
their own outputs with the release's profiles (`installer/release/artifacts.tsv`: runtime.wasm
with `release-wasm`, media.wasm with `--release`, a static musl release `bathys-sandbox`) into
the same target directory before the first test, unless `BATHYS_E2E_PREBUILT` is set; they need
`npm ci` at the repository root (esbuild, `@bathysphere/sdk`) and, for `e2e_shim`, Chromium
(`BATHYS_TEST_CHROMIUM`, else `/opt/pw-browsers/chromium`; skipped with a message without it,
or failed when `BATHYS_TEST_REQUIRE_CHROMIUM=1`, as in CI).

Commands: `cargo test -p bathys-hostd` (everything), `cargo test -p bathys-hostd --test smoke`,
`cargo test -p bathys-hostd --test e2e_plugin -- --nocapture` (with the `MEASURE` lines),
`cargo clippy -p bathys-hostd --all-targets -- -D warnings`.

## 12. Decisions that need a proto or spec change

- `state.json` is exactly proto `StateFile` (`pluginSettings`, `hardwareConfirms`, `suspended`
  and `shimCallsSuspended` included, each written only when non-empty), so the CLI keeps every
  key. In memory `ctx::StateExt` still holds those four until M1, M3 and M5 read
  `StateDoc::file` directly.
- §9.1 provider revocations are proto `Revocations::providers` (strict); the registry hands
  them to M5 after each catalog refresh.
- proto `InitMsg` has no `memoryLimitMb` (the runtime accepts it); M1 adds it to the serialized
  `init`.
- The gamescope-environment path is proto `Paths::gamescope_environment_file()`.
- The spec does not say that `hello` comes first; hostd requires it (§10 above).
- Crash suspension persists across restarts until `plugin.enable` (the spec does not say).
- `crates/bathys-steam/plugin-callable.json` (§7.2) does not exist yet, so
  `steam::PLUGIN_CALLABLE_JSON` is an empty allowlist and every `steam.call` / `steam.store.get`
  is `EPERM` (fail closed). The shim's embedded copy (`packages/shim/src/plugin-callable.json`)
  must equal it; once the curated file lands, `PLUGIN_CALLABLE_JSON` becomes its
  `include_str!`.
- §5.3 refuses `clipboard.write` for 60 s after a host Copy button: renderers copy the text
  themselves and report it with `copy.done {plugin}` (§8.2, at most 4 per second per
  connection; shim-l3 sends the shim op of the same name), which calls
  `Broker::note_host_copy` (D-COPY-PATH).
- Host-owned dialogs (the Steam-restart confirm) have no plugin: proto `DialogOpenPush.plugin`
  is required, so M3 uses `steam::restart::HOST_DIALOG_ID` and the name "Bathysphere"; proto
  should define the constant.
- `net.fetch` to an IP literal is `EINVAL` (not a hostname, §3.2), not `EPERM`; the spec names
  only the undeclared-host case.
- TCP `Host`/`Origin` checks are proto `check_tcp_request` with the port the listener actually
  bound (`api::http::tcp_host_origin_ok`).
- There is no session cookie (D-WEB-AUTH: browsers send a 127.0.0.1 cookie to every port and
  uid on it). TCP clients send the token as `Authorization: Bearer`, as `?token=` on `GET /`,
  or, on the WebSocket upgrade, as the subprotocol `bathysphere.token.<token>` next to
  `bathysphere.v1`, which hostd selects (`bathys_proto::api::WS_PROTOCOL` and
  `WS_TOKEN_PROTOCOL_PREFIX`). `/` and `/app/*` need no credential.
- §8.5 paired devices live in `state/remote-devices.json`, which §2's state layout does not list.
- Safe mode by holding the chord 5 s at startup is not detectable: gamescope's action binding
  reports presses, not holds, and safe mode is decided before services start.
- A plugin's `layers` (`init.layers`) are fixed for a sandbox run: a layer turning on or off
  reaches `plugin.info` at once but `init.layers` only at the next start.
- `files/` holds at most 16,384 entries (`broker::fs::MAX_ENTRIES`; the spec has no entry
  limit): a write that would pass it, its new parent directories counted, is `EQUOTA` before
  anything is created, which bounds the directory blocks the byte quota does not count.
- At most 16 consent requests are pending (`consent::MAX_PENDING`; the spec has no limit):
  each holds a staged package in memory and a web client may start catalog installs, so the
  oldest is dropped for a new one.
- A `link.open` press is the activation of its own `ui.openUrl` flow (§8.2) and is spent on it
  (`Broker::open_link` clears the plugin's activation slot); it never also pays for another
  gated call.
- The Steam restart rule's conditions are checked again after the running-game confirm (the
  dialog can stay open for minutes): Steam's pid, its 90 s uptime, the short-session tracker
  and the running games must still be what the user confirmed.
- A downloaded catalog package must match the snapshot's TUF target metadata and be marked as a
  catalog package (`check_downloaded`), in hostd as well as in bathys-store.
- Text a plugin chooses (a thrown error message, its sandbox's stderr) reaches hostd's own log
  only with control characters escaped (`Core::host_log`).
- The CDP WebSocket (and the Origin probe) connect only to `ws://<cdp host>:<port>/devtools/page/<id>`
  of the listener whose owner was checked (`steam::cdp::debugger_url_ok`), never to another
  address a `/json` listing names.
