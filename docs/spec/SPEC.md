# Bathysphere build specification v1

This is the contract every component is built against. If code and this file disagree, fix one of
them in the same change. Section numbers are stable; other docs link to them.

## 0. What Bathysphere is

A plugin platform for Steam's gaming mode (SteamOS, Bazzite, other gamescope sessions) that puts
each feature on the most stable layer that can deliver it:

| Layer | Where | Needs Steam's debug port | Breaks on Steam updates |
|---|---|---|---|
| L0 | Below Steam: steamos-manager (hardware), gamescope (looks, atoms), files Steam reads (artwork, startup movies), `steam://` URLs, Steam's on-disk data (read-only) | no | rarely |
| L1 | Our own UI outside Steam: the gamescope **overlay** window, the **Home** app (a non-Steam shortcut), the **phone/web UI** | no | no |
| L2 | A thin **shim** injected into Steam's `SharedJSContext`, using only measured-stable seams (§7) | yes | rarely; contract CI watches |
| L3 | Optional, quarantined Steam-internals points (Quick Access tab, game-page section, context menu, themes); health-gated | yes | yes, may pause |

Plugin logic always runs in the host's sandbox (§5), never inside Steam. Plugins describe UI as
declarative trees (§6); the host draws them on whichever surfaces are healthy on this device.

Robustness label shown in the store, computed from the highest layer a plugin declares (§3.4):
"Runs outside Steam" (L0/L1), "Uses Steam's stable API" (L2), "May pause after Steam updates" (L3).

## 1. Repository layout and ownership

```
crates/                      Rust workspace (edition 2021, MSRV = toolchain in rust-toolchain.toml)
  bathys-proto/              shared types: manifest, permissions, runtime protocol, UI tree, hostd API
  bathys-runtime/            plugin runtime: QuickJS (rquickjs) program; target wasm32-wasip1 (shipping) + native (tests)
  bathys-sandbox/            lib: launch one sandbox per plugin (bwrap + Landlock + seccomp); bin `bathys-sandbox`: wasmtime host for runtime.wasm
  bathys-steam/              L0 Steam integration (VDF, library, users, shortcuts, artwork, launch, running app) + CDP client/injector for L2/L3
  bathys-system/             steamos-manager client, system info, gamescope (atoms, action binding, looks), InputPlumber
  bathys-store/              package format (.bpk), TUF client, catalog, revocation, rollout, installed-plugin store; bin `bathys-catalog` (catalog admin)
  bathys-hostd/              bin `bathys-hostd`: daemon (lifecycle, broker, API server, consent, settings, shim injection)
  bathys-overlay/            bin `bathys-overlay`: native renderer (egui) for the overlay and Home windows
  bathys-cli/                bin `bathys`: admin/user CLI talking to hostd
packages/                    npm workspaces (Node 22, TypeScript 5, esbuild; ESM)
  sdk/                       @bathysphere/sdk            (MIT)  plugin API + UI builders + JSX runtime
  renderer/                  @bathysphere/renderer       (MIT)  web renderer for UI trees + gamepad/keyboard focus engine
  plugin-cli/                @bathysphere/plugin-cli     (MIT)  `bathys-plugin`: create, validate, build, pack, dev
  fake-host/                 @bathysphere/fake-host      (MIT)  host emulator for plugin tests and `bathys-plugin dev`
  codemod/                   @bathysphere/codemod        (MIT)  Decky plugin -> Bathysphere skeleton + report
  shim/                      @bathysphere/shim           (GPL)  L2 adapter + bootstrap injected into Steam
  shim-l3/                   @bathysphere/shim-l3        (GPL)  L3 points (quarantined, health-gated)
apps/web/                    phone / desktop-browser UI served by hostd (GPL)
tools/compat-ci/             L2 contract builder, Steam-build replay, shim lint (Python 3.11+)
tools/review/                catalog review pipeline: deterministic checks + LLM review (Node)
store-template/              files for the separate catalog repository (CI workflows, layout, key ceremony)
template/                    plugin template (BSD-3-Clause)
examples/                    example plugins (BSD-3-Clause)
installer/                   user-level install/uninstall, systemd --user unit
schemas/                     JSON Schemas generated from / checked against bathys-proto (MIT)
docs/                        user, author, porting, security, device-testing docs
```

Rules for all code:
- SPDX header on every source file (see `LICENSING.md` for which licence).
- No root. Nothing here runs as root or asks for sudo. Hardware changes go through steamos-manager.
- Fail closed: if a check cannot run (no sandbox, bad signature, unknown permission), refuse.
- No telemetry, no network calls except those in `PRIVACY.md`.
- Tests run in CI without a Steam Deck: anything device-only is behind a trait with a fake.

## 2. Paths and processes

| What | Path |
|---|---|
| install prefix (user-level) | `~/.local/lib/bathysphere/` (`bin/`, `share/`); `BATHYS_PREFIX` overrides |
| runtime module | `$prefix/share/bathysphere/runtime.wasm` (`BATHYS_RUNTIME_WASM` overrides) |
| web UI assets | `$prefix/share/bathysphere/web/` |
| shim bundles | `$prefix/share/bathysphere/shim/shim.js`, `shim-l3.js` |
| data | `$XDG_DATA_HOME/bathysphere/` (default `~/.local/share/bathysphere/`) |
| installed plugins | `data/plugins/<id>/<version>/` (extracted, read-only after install), `data/plugins/<id>/current` -> symlink to version dir |
| plugin storage | `data/plugin-data/<id>/` (`storage.json`, `secrets.bin`, `files/`) |
| state | `$XDG_STATE_HOME/bathysphere/` (`state.json`: enabled set, granted permissions, settings; `tuf/`; `logs/`) |
| sockets | `$XDG_RUNTIME_DIR/bathysphere/hostd.sock` (0600, dir 0700) |
| TCP | `127.0.0.1:33771` HTTP+WebSocket for web UI and shim; LAN bind only when remote access is on (§8.5) |
| token | `$XDG_RUNTIME_DIR/bathysphere/token` (0600), random 32 bytes hex, new each hostd start |

Processes: `bathys-hostd` (one per user session; `systemd --user` unit `bathysphere-hostd.service`),
one `bathys-sandbox` per active plugin (child of hostd), `bathys-overlay --mode overlay` (started by
hostd on demand in a gamescope session), `bathys-overlay --mode home` (started by Steam through the Home
shortcut). All run as the logged-in user.

All env/paths resolve through `bathys_proto::paths` so tests can point everything at a temp dir with
`BATHYS_HOME=<dir>` (sets data, state, runtime dirs under it).

## 3. Plugin package and manifest

### 3.1 Package (`.bpk`)

A gzip-compressed tar (ustar) with these entries at the root (no leading `./` required, both accepted):

```
manifest.json      required
main.js            required: one ES2023 module, bundled, no imports (built by bathys-plugin build)
assets/            optional: png, jpg, webp, json, cube (3D LUT), fx (ReShade), txt; max 20 MB total
i18n/<lang>.json   optional: string tables
README.md LICENSE CHANGELOG.md   README and LICENSE required for the catalog
```

Extraction rules (bathys-store): regular files and directories only (no symlinks, hardlinks, devices),
no absolute paths or `..`, names `[A-Za-z0-9._/-]`, at most 2,000 entries, 50 MB uncompressed, files
written 0644, dirs 0755, then the version dir is made read-only (0555/0444).

### 3.2 manifest.json (v1)

```json
{
  "manifestVersion": 1,
  "id": "io.github.alice.battery-notes",
  "name": "Battery Notes",
  "version": "1.2.0",
  "description": "Keep notes per game.",
  "authors": ["alice"],
  "license": "MIT",
  "source": "https://github.com/alice/battery-notes",
  "api": "^1.0",
  "main": "main.js",
  "icon": "assets/icon.png",
  "categories": ["utilities"],
  "contributes": {
    "panels":             [{ "id": "main", "title": "Battery Notes", "icon": "assets/icon.png" }],
    "gamePageSections":   [{ "id": "notes", "title": "Notes" }],
    "quickAccessTabs":    [{ "id": "qam", "title": "Battery Notes", "icon": "assets/icon.png" }],
    "libraryContextMenu": [{ "id": "open-notes", "label": "Notes…" }],
    "commands":           [{ "id": "toggle", "title": "Toggle notes" }],
    "background": false,
    "themes":             [{ "id": "midnight", "title": "Midnight", "tokens": "assets/midnight.json" }],
    "looks":              [{ "id": "warm", "title": "Warm", "lut": "assets/warm.cube" }]
  },
  "permissions": ["storage", "steam.apps.read"],
  "network": ["api.example.com"],
  "settings": [
    { "key": "showPlaytime", "type": "toggle", "label": "Show playtime", "default": true },
    { "key": "fontSize", "type": "slider", "label": "Font size", "min": 10, "max": 24, "step": 1, "default": 14 },
    { "key": "mode", "type": "select", "label": "Mode", "options": [{"value":"a","label":"A"}], "default": "a" },
    { "key": "name", "type": "text", "label": "Name", "default": "" }
  ]
}
```

Validation (bathys-proto `Manifest::parse` + `validate`, mirrored in `schemas/manifest.schema.json`):
- `id`: reverse-DNS, `^[a-z0-9]+(\.[a-z0-9-]+){2,}$`, max 128 chars. `version`: semver 2.0. `api`: semver range;
  host API version is `1.0.0`. `name` 1–64 chars, `description` 1–300 chars.
- Contribution ids `^[a-z0-9][a-z0-9-]{0,47}$`, unique per kind. Max 8 per kind.
- `network`: exact lowercase hostnames (no wildcards, no IPs, no ports, no `localhost`, no `.local`/`.internal`/`.lan`),
  max 16. Non-empty `network` requires permission `network`.
- `permissions`: only the names in §3.3; unknown names are an error. `tier` is reserved and must be absent or `"sandboxed"`.
- Paths (`main`, `icon`, `tokens`, `lut`) are relative, inside the package, and must exist (checked at pack/install).
- `settings`: max 32; `key` `^[a-zA-Z][a-zA-Z0-9_]{0,31}$`.

### 3.3 Permissions (v1)

| Permission | Methods it allows (§5.3) | Layer | Notes |
|---|---|---|---|
| (none needed) | `log`, `timers`, `settings.get`, `ui.*`, `plugin.info` | – | always allowed |
| `storage` | `storage.get/set/delete/keys` | L1 | JSON values, 1 MB quota per plugin |
| `secrets` | `secrets.get/set/delete` | L1 | encrypted at rest (XChaCha20-Poly1305, key file 0600) |
| `files.plugin` | `fs.read/write/list/delete/stat` under the plugin's `files/` dir | L1 | 50 MB quota |
| `notifications` | `toasts.show` | L1 | rate-limited 1/s, 10/min |
| `network` | `net.fetch` | L1 | https only, hosts in `network` only, §5.4 |
| `steam.apps.read` | `steam.apps.list/details/current` | L0 (files) or L2 (shim) | |
| `steam.apps.launch` | `steam.apps.launch` | L0 (`steam://rungameid/`) | |
| `steam.user.read` | `steam.user.current` | L0 (loginusers.vdf) or L2 | persona name + SteamID64 |
| `steam.artwork` | `steam.artwork.set/reset` | L0 (userdata grid folder) | png/jpg ≤ 10 MB, only for kinds grid/hero/logo/icon/wide |
| `system.info` | `system.info` | L0 | model, OS, battery |
| `system.performance` | `system.tdp.get/set`, `system.gpu.get/set`, `system.profile.get/set` | L0 (steamos-manager) | bounded by device limits |
| `system.battery` | `system.chargeLimit.get/set` | L0 (steamos-manager) | |
| `display.looks` | `display.look.set/clear` | L0 (gamescope) | only the plugin's own `looks` assets |
| `clipboard.write` | `clipboard.write` | L1 | text ≤ 64 KB |
| `steam.shim` | `steam.call` (L2 contract methods only), `steam.store.get` | L2 | method must be in the L2 contract allowlist |

Contributions imply layers: `panels`, `commands`, `settings` → L1; `looks` → L0; `quickAccessTabs`,
`gamePageSections`, `libraryContextMenu`, `themes` → L3. Permission `steam.shim` → L2.
hostd refuses any call or contribution whose layer the plugin did not declare through these.

### 3.4 Robustness label

`bathys_proto::layers::robustness(&Manifest) -> Robustness`: `OutsideSteam` if the highest layer is L0/L1,
`StableApi` if L2, `MayPause` if L3. Store and UI show the three plain-word labels from §0 plus live status
per surface on this device: `works`, `paused` (layer unhealthy on this Steam build), `unavailable` (not on this device).
Gamepage sections and Quick Access tabs also appear on L1 (the plugin's page in the overlay/Home app), so an L3 pause
never hides a plugin's whole UI.

## 4. hostd responsibilities

- **Registry & lifecycle**: install (from catalog via TUF, or local `.bpk` in developer mode), enable/disable,
  update, rollback to the previous installed version, uninstall (keeps data unless `purge`).
  A sandbox starts lazily (surface opened, command, event subscription, `background: true` at session start),
  stops after 60 s idle with no open surface and no `background`. Crash → restart with backoff 1 s, 5 s, 30 s;
  5 crashes in 10 minutes → plugin is suspended and the user is told.
- **Broker** (§5.3): every runtime call is checked against granted permissions, rate-limited (token bucket 50/s,
  burst 200, per plugin), executed, and logged at debug level.
- **Consent**: permissions are granted at install/update in a consent prompt shown only in host windows outside
  Steam (overlay or Home, connected over the unix socket with peer-credential check) or the CLI (`bathys install`
  with an interactive terminal). Web/TCP clients can start an install but the grant must be confirmed in one of those.
  An update that adds permissions or network hosts needs new consent; until then the old version stays.
- **Revocation**: on each catalog refresh (and at start), revoked versions are disabled immediately and the user is told.
- **Safe mode**: `bathys-hostd --safe` or holding the overlay chord for 5 s at startup starts with all plugins disabled.
- **Health**: per layer `ok | degraded | off | unavailable`, with reasons; Steam build id (from shim) and contract probe.
- **Shim**: only when the user turned L2 (and optionally L3) on: ensure Steam's debug flag file exists
  (`~/.steam/steam/.cef-enable-remote-debugging`, or `~/.var/app/com.valvesoftware.Steam/data/Steam/` for Flatpak Steam; created by us only after the notice, removed when turned off if we
  created it and Decky is absent), find the `SharedJSContext` target over CDP at `127.0.0.1:8080`, inject
  `shim.js` (and `shim-l3.js` if L3 on and healthy) with a per-start token embedded, re-inject when the target
  reloads (poll `/json` every 2 s while Steam runs).
- **Overlay**: in a gamescope session, start `bathys-overlay --mode overlay` on first toggle (chord, CLI
  `bathys overlay toggle`, or the web UI), keep it hidden after first use for fast re-open.
- Settings in `state.json` (`settings` object): `catalogUrl`, `autoUpdate` (bool, default true), `layers.l2` (false),
  `layers.l3` (false), `remote.enabled` (false), `developerMode` (false), `overlay.chord` (default `"guide+lb"` mapped by Steam
  chord layout to keysym in §8.4), `rollout.installSeed` (random, local only).

## 5. Sandbox, runtime and broker

### 5.1 Sandbox (bathys-sandbox)

One OS process per active plugin. Launch (lib `bathys_sandbox::spawn(&SandboxSpec) -> Result<SandboxChild>`):

```rust
pub struct SandboxSpec {
    pub plugin_dir: PathBuf,     // extracted, read-only package dir -> /plugin
    pub runtime_wasm: PathBuf,   // -> /app/runtime.wasm
    pub exec: PathBuf,           // the bathys-sandbox binary -> /app/bathys-sandbox
    pub memory_limit_mb: u32,    // default 64 (wasm linear memory cap)
    pub isolation: Isolation,    // Full (bwrap+landlock+seccomp) | NoBwrap (landlock+seccomp) ; never None
}
pub struct SandboxChild { pub stdin: ChildStdin, pub stdout: ChildStdout, pub stderr: ChildStderr, child: Child, pub report: IsolationReport }
```

- **Full**: `bwrap --unshare-all --unshare-user --die-with-parent --new-session --clearenv --cap-drop ALL
  --ro-bind <exec> /app/bathys-sandbox --ro-bind <runtime.wasm> /app/runtime.wasm --ro-bind <plugin_dir> /plugin
  --proc /proc --dev /dev --tmpfs /tmp` plus read-only binds of only the shared libraries the exec needs
  (none if it is statically linked, which is preferred: build for `x86_64-unknown-linux-musl` when available).
  No network namespace access (`--unshare-net` via `--unshare-all`), no `/run`, no `/home`, no X11/Wayland/D-Bus sockets.
- Inside, before loading any wasm, `bathys-sandbox` sets `PR_SET_NO_NEW_PRIVS`, applies Landlock (best ABI available,
  read-only `/app` and `/plugin`, nothing else; abort if Landlock is unavailable and `--require-landlock` is set, which hostd
  always sets on kernels ≥ 5.13), then a seccomp allowlist filter (deny `socket`, `connect`, `ptrace`, `process_vm_*`,
  `mount`, `unshare`, `setns`, `bpf`, `perf_event_open`, `keyctl`, `userfaultfd`, `execve` after start, … ; kill process on violation).
- **NoBwrap** (bwrap missing or blocked): same exec, same Landlock + seccomp, started directly; health shows "reduced isolation".
  If neither bwrap nor Landlock works, hostd refuses to start sandboxes (fail closed) unless `developerMode`.
- `IsolationReport { bwrap: bool, landlock_abi: Option<u32>, seccomp: bool }` is read from the exec's first stderr line
  `BATHYS-ISOLATION {"bwrap":..,"landlock_abi":..,"seccomp":..}`; hostd shows it in health.

`bathys-sandbox` (bin) runs `/app/runtime.wasm` in wasmtime with WASI preview1: stdin/stdout/stderr inherited (pipes to
hostd), preopened dir `/plugin` read-only, no env, no args except `--plugin-dir /plugin`, no sockets, no clocks beyond
monotonic/realtime, linear memory capped (`StoreLimits`), stack/epoch limits: a watchdog increments the epoch every 10 ms and
the store traps if wasm runs more than 2 s without blocking on stdin (runaway loop). On trap: exit code 70 with a stderr line
`BATHYS-TRAP <reason>`. Optional `--cache <dir>` for precompiled modules (outside the sandbox only; inside, no cache).

### 5.2 Runtime protocol (stdio, newline-delimited JSON, UTF-8, one object per line, max 1 MiB per line)

Host → runtime:
```
{"t":"init","manifest":{...},"api":"1.0.0","locale":"en","layers":{"l0":true,"l1":true,"l2":false,"l3":false},"settings":{...}}
{"t":"result","id":7,"ok":true,"v":<any>}                       reply to a runtime call
{"t":"result","id":7,"ok":false,"e":{"code":"EPERM","message":"..."}}
{"t":"invoke","id":3,"m":"<method>","p":{...}}                   host asks the plugin something; runtime answers with "reply"
{"t":"timer","id":12}                                            a timer the runtime set has fired
{"t":"shutdown"}
```
Runtime → host:
```
{"t":"ready"}                                                    after main.js evaluated and plugin registered
{"t":"call","id":7,"m":"storage.get","p":{"key":"x"}}             broker call (§5.3)
{"t":"reply","id":3,"ok":true,"v":<any>} | {"t":"reply","id":3,"ok":false,"e":{"code":"EPLUGIN","message":"..."}}
{"t":"tree","surface":"panel","id":"main","tree":<UI tree>}       push a new tree for an open surface
{"t":"timer.set","id":12,"ms":250}  {"t":"timer.clear","id":12}
{"t":"log","level":"debug|info|warn|error","msg":"..."}
```
Error codes: `EPERM` (permission not granted / layer not declared), `EINVAL`, `ENOTSUP` (not available on this device),
`ERATE`, `EQUOTA`, `ENET`, `ETIMEDOUT`, `EINTERNAL`, `EPLUGIN` (plugin threw).

Invoke methods (host → plugin): `activate {settings}`, `deactivate {}`, `render {surface, id, ctx}` → UI tree,
`ui.event {surface, id, handler, value}`, `surface.closed {surface, id}`, `event {name, payload}`,
`command {id, ctx}`, `menu {id, ctx}`, `settings.changed {key, value, settings}`.
`surface` is one of `panel | gamePageSection | quickAccessTab`; `ctx` is `{}` for panels and quick access tabs, `{appid}` for game-page sections and menus.
Events (`event.name`): `app.started {appid}`, `app.stopped {appid}`, `gamePage.opened {appid}`, `session.resume`,
`session.suspend`, `overlay.shown`, `overlay.hidden`, `battery.changed {percent, charging}`.
A plugin receives events only for names it subscribed to (`events.subscribe` call). Hosts time out invokes after 5 s.

The runtime installs this bridge before evaluating `/plugin/main.js` as an ES module:
```ts
globalThis.__bathys = {
  version: 1,
  manifest, layers, locale,                                       // from init
  call(method: string, params?: unknown): Promise<unknown>,       // rejects with Error{code,message}
  onInvoke(handler: (method: string, params: any) => unknown | Promise<unknown>): void,
  pushTree(surface: string, id: string, tree: unknown): void,
  log(level: "debug"|"info"|"warn"|"error", ...args: unknown[]): void,
};
```
plus `console.*` (→ `log`), `setTimeout/clearTimeout/setInterval/clearInterval` (→ `timer.*`), `queueMicrotask`,
`TextEncoder/TextDecoder` (UTF-8), `atob/btoa`, `structuredClone` (JSON-compatible values). No `eval`/`Function` constructor
(the runtime disables them), no dynamic `import()`, no module loader beyond main.js. The runtime caps QuickJS heap at the
sandbox memory limit minus 8 MB and stack at 512 KB. It is a single-threaded loop: run jobs → flush output → block reading
the next stdin line.

### 5.3 Broker methods (runtime `call`)

All params/results are JSON. Permission per §3.3. Unknown method → `EINVAL`.
```
plugin.info {} -> {id, version, dataDir:"(virtual)", layers}
settings.get {} -> {<key>: value}
events.subscribe {names:[...]} -> {}
storage.get {key} -> value|null ; storage.set {key, value} ; storage.delete {key} ; storage.keys {} -> [..]
secrets.get {key} -> string|null ; secrets.set {key, value:string} ; secrets.delete {key}
fs.read {path, encoding?:"utf8"|"base64"} ; fs.write {path, data, encoding?} ; fs.list {path?} ; fs.delete {path} ; fs.stat {path}
toasts.show {title, body?, durationMs?}
net.fetch {url, method?, headers?, body?, bodyEncoding?:"utf8"|"base64", timeoutMs?} -> {status, headers, body, bodyEncoding}
steam.apps.list {installedOnly?:bool} -> [{appid, name, installed, sizeOnDisk?, lastPlayed?, playtimeMinutes?}]
steam.apps.details {appid} -> {appid, name, installed, installDir?, sizeOnDisk?, buildId?, lastUpdated?}
steam.apps.current {} -> {appid, name}|null
steam.apps.launch {appid} -> {}
steam.user.current {} -> {steamid, persona}|null
steam.artwork.set {appid, kind:"grid"|"hero"|"logo"|"icon"|"wide", data(base64)} ; steam.artwork.reset {appid, kind}
system.info {} -> {vendor, product, os:{id, name, version}, kernel, battery:{percent, charging}|null, steamos:bool}
system.tdp.get {} -> {watts, min, max}|ENOTSUP ; system.tdp.set {watts} (clamped? no: EINVAL outside [min,max])
system.gpu.get {} -> {level, levels:[..], clockMhz?, min?, max?} ; system.gpu.set {level, clockMhz?}
system.profile.get {} -> {profile, available:[..]} ; system.profile.set {profile}
system.chargeLimit.get {} -> {percent, min, max} ; system.chargeLimit.set {percent}
display.look.set {id} ; display.look.clear {}
clipboard.write {text}
steam.call {method:"Namespace.Method", args:[..]} -> any   (L2: contract allowlist + arity check)
steam.store.get {store, path} -> any                        (L2: read-only, allowlisted store members)
ui.refresh {surface, id} -> {}                               (host calls render again and pushes)
```
Steam reads prefer L2 when the shim is healthy, else L0 files. Results have the same shape either way.

### 5.4 Network egress (`net.fetch`)

https only; host must equal one of the manifest's `network` hosts (case-insensitive, no subdomains); port 443 only;
the resolved IPs must be public (reject loopback, private, link-local, CGNAT, multicast, unique-local v6, mapped v4);
connect to the vetted IP (no re-resolve); no redirects followed automatically (3xx returned to plugin, which may fetch the
`Location` only if it is an allowed host); request body ≤ 1 MB, response ≤ 5 MB, timeout ≤ 30 s (default 15 s);
headers `Host`, `Connection`, `Proxy-*`, `Cookie` from the plugin are dropped; no cookie jar; User-Agent `Bathysphere/<ver> (<plugin id>)`.

## 6. UI trees

JSON tree. Every node: `{"type": "...", "key"?: string, ...props, "children"?: [nodes]}`. Handler props hold
string ids `"h:<n>"` that the SDK maps back to functions; the host returns them in `ui.event.handler`.

| type | props | focusable |
|---|---|---|
| `panel` | `title?` | root only |
| `section` | `title?` | |
| `row`, `column` | `gap?: 0..4`, `align?: start|center|end` | |
| `text` | `text`, `variant?: body|caption|heading|mono|muted`, `wrap?: bool` | |
| `image` | `src` (`asset:<path>` from the package, or `data:image/png|jpeg|webp;base64,…` ≤ 256 KB), `alt`, `width?`, `height?` | |
| `divider`, `spacer` | | |
| `progress` | `value` (0..1 or null for busy), `label?` | |
| `badge` | `text`, `tone?: neutral|good|warn|bad` | |
| `button` | `label`, `icon?`, `variant?: primary|secondary|danger`, `disabled?`, `onClick` | yes |
| `toggle` | `label`, `description?`, `value: bool`, `disabled?`, `onChange` (value: bool) | yes |
| `slider` | `label`, `min`, `max`, `step`, `value`, `valueLabel?`, `notches?: [{value,label}]`, `onChange` (value: number) | yes |
| `select` | `label`, `options: [{value, label}]`, `value`, `onChange` (value: string) | yes |
| `textField` | `label`, `value`, `placeholder?`, `onChange?` (value: string), `onSubmit?` (value: string), `secret?: bool` | yes |
| `list` | children of type `listItem` | |
| `listItem` | `label`, `description?`, `icon?`, `trailing?: string`, `onClick?` | if onClick |
| `tabs` | `tabs: [{id, label}]`, `value`, `onChange` (value: string); children = content of the current tab | yes (tab strip) |

Limits (validated by host before drawing; violation → error card instead of the tree): ≤ 2,000 nodes, depth ≤ 32,
any string ≤ 4 KB, serialized tree ≤ 512 KB, ≤ 500 handlers.

Navigation (both renderers): D-pad/arrow keys move focus spatially between focusable nodes; A/Enter activates;
B/Escape goes back (closes the surface or the select popup); LB/RB or Q/E switch tabs; slider changes with left/right
while focused (step), with D-pad repeat (400 ms delay, 50 ms interval). Focus is restored by `key` (or path) across re-renders.

## 7. L2 contract (the shim's only view of Steam)

Allowed in `packages/shim` (enforced by `tools/compat-ci` lint):
- `SteamClient.<Namespace>.<Method>` for names in `packages/shim/src/contract.generated.ts`
  (generated by compat-ci from Steam builds; carries the expected arity per method), called through the adapter's
  `call(key, ...args)` which probes `typeof` and checks arity at runtime.
- The 13 core stores/globals on `window`: `SteamUIStore`, `App`, `uiStore`, `settingsStore`, `appStore`, `collectionStore`,
  `appDetailsStore`, `g_PopupManager`, `LocalizationManager`, `friendStore`, `appAchievementProgressCache`, `securitystore`,
  `FocusNavController` (the list in `tools/compat-ci`; members are probed at runtime, never assumed).
- `vgp_*` gamepad events and `GamepadButton` values (listen only).
- Localization keys through `LocalizationManager`.
Forbidden in L2: hashed class names, class maps, webpack/vite module lookup, React internals (`__reactFiber`, `_owner`, props
patching), `toString()` code matching, DOM queries on Steam's markup. Those belong in `packages/shim-l3` only.

Shim ↔ hostd: WebSocket to `ws://127.0.0.1:33771/api/ws` with the token embedded at injection time (kept in a closure,
never on `window`), `hello {client:"shim", steamBuild, contract:{ok, missing:[..], arity:[..]}}`. hostd sends
`shim.call {id, method, args}` / `shim.store {id, store, path}`; shim answers `shim.result {id, ok, v|e}` and pushes
`shim.event {name, payload}` (`app.started`, `app.stopped`, `gamePage.opened`, `steam.suspend`, `steam.resume`).
L3 (`shim-l3.js`, injected separately) adds: Quick Access tab, game-page section, library context menu entries, theme
tokens; each point self-tests and reports `l3.health {point, ok, reason}`; a failing point unmounts itself and the
host shows "paused on this Steam build".

## 8. hostd API (HTTP + WebSocket)

### 8.1 Transport and auth
- Unix socket `hostd.sock` (HTTP/1.1; WebSocket upgrade at `/api/ws`): trusted local clients (CLI, overlay, Home).
  Peer credentials must match hostd's uid. Only these clients may answer consent prompts (`consent.answer`).
- TCP `127.0.0.1:33771`: web UI and shim. Every `/api/*` request needs the token (`Authorization: Bearer <token>` or
  `?token=` on the WebSocket URL). The token is never served over HTTP. No CORS headers are sent. `Origin` must be absent,
  `http://127.0.0.1:33771`, or `https://steamloopback.host` (shim); anything else → 403.
- Static: `GET /` and `/app/*` → web UI (needs `?token=` once; the page keeps it in sessionStorage), `GET /plugin-assets/<id>/<path>`
  → package assets with `Content-Security-Policy: sandbox; default-src 'none'`, `X-Content-Type-Options: nosniff`, allowlisted types only.

### 8.2 WebSocket messages
Request `{"id":1,"op":"plugins.list","p":{}}` → response `{"id":1,"ok":true,"v":...}` or `{"id":1,"ok":false,"e":{code,message}}`.
Server push: `{"ev":"<name>","p":{...}}`.

Ops:
```
hello {client:"cli"|"overlay"|"home"|"web"|"shim", version} -> {hostVersion, api:"1.0.0", trusted:bool}
health {} -> {layers:{l0,l1,l2,l3}:{state, reason?}, isolation, steam:{running, build?}, gamescope:{present, actionBinding:bool}}
plugins.list {} -> [{id, name, version, enabled, state:"running"|"stopped"|"crashed"|"suspended"|"revoked", robustness, contributes, permissions, granted, surfaces:[{surface,id,title,status}] }]
plugin.enable {id} ; plugin.disable {id} ; plugin.uninstall {id, purge?} ; plugin.rollback {id}
plugin.settings.get {id} -> {...} ; plugin.settings.set {id, key, value}
plugin.logs {id, lines?} -> [..]
install.start {source:"catalog", id, version?} | {source:"file", path} -> {consentId, plugin:{...}, permissions, network, robustness}
consent.answer {consentId, accept:bool} -> {}            (trusted clients only)
consent.pending {} -> [..]                                (trusted clients; also pushed as ev "consent.request")
update.check {} -> [{id, from, to, needsConsent}] ; update.apply {id}
store.catalog {refresh?:bool} -> {plugins:[...], fetchedAt} ; store.search {q, category?}
surface.open {plugin, surface, id, ctx} -> {tree} ; surface.close {plugin, surface, id}
ui.event {plugin, surface, id, handler, value?} -> {}
command.run {plugin, id, ctx?} ; menu.run {plugin, id, ctx}
settings.get {} ; settings.set {key, value}               (layers.* and remote.* need a trusted client)
overlay.toggle {} ; overlay.show {} ; overlay.hide {}
remote.pair.start {} -> {code, expiresAt} (trusted) ; remote.devices {} ; remote.revoke {deviceId}
```
Pushes: `surface.tree {plugin, surface, id, tree}`, `toast {plugin, title, body}`, `plugins.changed {}`, `health.changed {}`,
`consent.request {...}` (trusted only), `overlay.visibility {shown}`, `l3.mounts {points:[...]}` (shim only).

### 8.3 Overlay and Home (bathys-overlay)
Native egui app. Connects to the unix socket as `overlay` or `home`. Screens: plugin list (with robustness label and live
status), plugin page (its panels, game-page sections for the current game, quick access tabs, commands, settings form generated
from `settings`), store (browse, search, details, install with consent prompt), updates, host settings (layers with the
debug-port notice, remote access pairing), health. Draws UI trees with the §6 rules. Input: keyboard (Steam maps the pad to
keys/mouse while the overlay has `STEAM_INPUT_FOCUS`), mouse/touch, and gamepads through gilrs when the device exposes them.
In overlay mode it sets on its X11 window: `STEAM_OVERLAY=1`, `STEAM_INPUT_FOCUS=1` while shown (0 when hidden),
`GAMESCOPE_EXTERNAL_OVERLAY` as fallback per probe; hides itself on B from the root screen.

### 8.4 Chord trigger
hostd binds a keysym through gamescope's `gamescope_action_binding` protocol (when the probe finds it on
`$GAMESCOPE_WAYLAND_DISPLAY`) and toggles the overlay when it fires. Default keysym `XF86Launch9` with Ctrl+Shift
(user binds a Steam Guide chord to that key combination in Steam's controller settings; docs explain). Both `no_block`
meanings are handled (probe at startup by version list). Fallbacks: `bathys overlay toggle` (bind it in Steam Input as a
command), the Home app, the phone UI.

### 8.5 Remote (phone) access
Off by default. When on, hostd also listens on `0.0.0.0:33772` (HTTP only to the web UI and `/api/ws`), and accepts a device
only after pairing: a trusted client shows a 6-digit code valid 2 minutes; the phone enters it; hostd issues a per-device
token (stored hashed). Remote devices can never answer consent prompts or change layer/remote settings.

## 9. Store and catalog

### 9.1 Catalog repository (static files, TUF)
```
metadata/1.root.json root.json timestamp.json snapshot.json targets.json   (TUF; delegation "plugins" for packages/*)
targets/index/catalog.json                 all plugins: id, name, description, authors, categories, icon target, versions
targets/index/revocations.json             {"revoked":[{"id","versions":"<semver range>","reason","action":"disable"|"uninstall"}]}
targets/packages/<id>/<id>-<version>.bpk
targets/icons/<id>.png
```
Target custom metadata for a `.bpk`: `{id, version, api, permissions, network, robustness, layers, sourceCommit,
review:{reportTarget, approvedBy, date}, rollout:{percent, since}}`. Roles: root 3-of-5 offline keys; targets and the
`plugins` delegation signed in the release job after a maintainer's approval; snapshot and timestamp online keys,
timestamp expires in 1 day. Clients pin `root.json` shipped with hostd and update it through TUF.

### 9.2 Client (bathys-store)
Uses the `tough` crate. `refresh()` → verify and cache metadata in `state/tuf/`; `catalog()`; `download(id, version)` → bytes
verified by TUF length+hashes; then `Package::open` checks (§3.1) and `Manifest` validation; manifest id/version must match the
target custom metadata. Staged rollout: version is offered if `u16::from_be_bytes(sha256(seed ‖ id ‖ version)[..2]) % 100 < percent`.

### 9.3 Submission pipeline (store-template/)
PR to the catalog repo adds `submissions/<id>.json` `{id, source:{repo, commit}, build:{cmd?}}`. CI builds the package from source
at that commit in a clean container (no network after `npm ci`), runs `tools/review` (deterministic checks + LLM review), uploads
the report as a CI artifact. A maintainer reads the report and approves; the release job builds again, compares hashes, signs and
publishes. Updates are reviewed as a diff against the last approved version. Public submissions open only when a second maintainer exists.

## 10. Testing
- Rust: `cargo test --workspace`. Device-only parts behind traits with fakes (steamos-manager via a zbus test server on a private
  bus, gamescope atoms against Xvfb when present, CDP against headless Chromium with a fake Steam page).
- Node: `npm test --workspaces` (node:test). Python: `python3 -m pytest tools`.
- End-to-end (`tests/e2e/`): build runtime.wasm, start hostd with `BATHYS_HOME=tmp`, create a local TUF catalog with
  `bathys-catalog`, install an example plugin from it, open its panel over the API, click, see the tree change; run the web UI in
  headless Chromium; run the overlay under Xvfb and screenshot; inject the shim into a fake Steam page over CDP.
