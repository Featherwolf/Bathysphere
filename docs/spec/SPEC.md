# Bathysphere build specification v1.2

This is the contract every component is built against. If code and this file disagree, fix one of
them in the same change. Section numbers are stable; other docs link to them. v1.1 and v1.2 keep every
v1 number and add subsections. "Changes in v1.1" and "Changes in v1.2 (Phase D)" at the end list every change.

Conventions:
- Sizes are bytes: KiB = 1,024, MiB = 1,048,576 (v1's "KB" and "MB" meant these). A limit written in
  bytes, KiB or MiB counts UTF-8 bytes. A limit written in chars counts Unicode scalar values, wherever it
  appears: manifest, broker params, UI props and hostd ops. JavaScript code counts with `[...s].length`,
  never `s.length`.
- Times are Unix milliseconds unless the field says seconds (`lastPlayed`, `lastUpdated`, `text.date`).
- Objects are strict. Where an object is expected (messages, params, `ctx`, nested values), an array,
  `null` or a scalar is invalid (`EINVAL`; §5.2 says which problems on the runtime pipe are protocol
  violations). Unknown fields are errors in manifests (except top-level `$schema`), broker params, hostd op
  params and UI props (element trees drop what §6.8 does not allow instead). `null` never stands in for an absent
  field; omit the field instead. `null` is valid
  only where a shape in this spec writes `null` or `|null`. In UI trees that is only `progress.value`,
  wherever a tree travels: the runtime `tree` line, `ui.modal.open` params, the `surface.open` result and the
  `surface.tree` and `modal.open` pushes. In params: `steam.apps.launchOptions.set` `vars` values,
  `storage.set` `value` (any JSON), `settings.set` `value` for `catalogUrl` and `overlay.chord`,
  `dialog.answer` `value`, the `layer` of the `layout` invoke and of the shim's `ui.layout` (§5.2), and the values in
  the `args` and `kwargs` of `backend.call` and `decky.call` and in the `args` of `backend.event` and `steam.callback`
  (any JSON). In results: wherever the result shape
  says `null` or `|null`, and `backend.call` (any JSON).
- An object never repeats a member name. `manifest.json`, `catalog.json`, `revocations.json` and catalog
  submissions that do, at any depth, are refused (for a manifest the issue is `duplicate` at the repeated
  member; `bathys-plugin validate` reports `manifest.duplicate-key`, tools/review a high finding).
- "No control characters" means no code point of General_Category Cc (C0 and C1), Cf, Zl, Zp, Co, Cs or Cn
  (the Unicode tables built into bathys-proto). It applies to every manifest string shown to a user: `name`,
  `description`, `authors`, every title and label, `reason`, instruction step `text`, select option `value`s
  and labels, and text-setting `default`s. `launchOptions` `values`, instruction `command` and `url` are
  printable ASCII (0x20–0x7E) only.
- JSON is UTF-8. A lone UTF-16 surrogate escape (`\ud800` without its pair) invalidates the whole
  document. Writers replace lone surrogates with U+FFFD before serialising: the runtime for every line
  it writes, the SDK for every tree.
- Goal 1: Bathysphere on an ONEXPLAYER 3 (CachyOS Handheld, Decky removed) with EnhancedGV, and a
  second tester on a stock Steam Deck. Today's `plugins/enhancedgv` is a native rewrite, not a fork; it becomes a
  Phase D fork (§9.3) once Phase D lands. "Phase A" marks what milestone M2 (OXP3Deck-lite) needed, "Phase B"
  what M3 (EnhancedGV) needs, and "Phase H" the hardware surface (§11); root work in goal 1 is a §3.2
  instruction card. All three phases are part of host API `1.1.0`.
- "Phase D" marks Decky compatibility: Decky plugins run as forks, their React frontends
  (§5.6) and Python backends (§5.5) unchanged in the sandbox, with Decky's APIs provided by host stand-ins
  written only from Decky's public definitions. It is host API `1.2.0`: bathys-proto, the
  schemas and the lists and tables its tests read (§1) carry Phase D's names, except the plugin-callable list's
  writes and registrations, which land with the first reviewed one (§7.2); hostd, the runtime, the native sandbox,
  Home and the installer serve them as phase 3 lands. hostd serves the element look (§6.8, §6.9), which the
  stand-ins (§5.6) and shim-l3 (§7.3) do not use yet.

## 0. What Bathysphere is

A plugin platform for Steam's gaming mode (SteamOS, Bazzite, CachyOS Handheld, other gamescope sessions)
that puts each feature on the most stable layer that can deliver it:

| Layer | Where | Needs Steam's debug port | Breaks on Steam updates |
|---|---|---|---|
| L0 | Below Steam: steamos-manager, power-profiles-daemon and a Hw1 provider (hardware, §11), root actions an administrator approved (§12), gamescope (looks, atoms), files Steam reads (artwork, startup movies), `steam://` URLs, Steam's on-disk data (read-only), world-readable sysfs and declared parts of the user session (read-only) | no | rarely |
| L1 | Our own UI outside Steam: the **Home** app (a non-Steam shortcut; the primary goal-1 surface), the gamescope **overlay** window (built; no default trigger), the **web UI** (built; bound only when enabled) | no | no |
| L2 | A thin **shim** injected into Steam's `SharedJSContext` over CDP, using only measured-stable seams (§7) | yes | rarely; contract CI watches |
| L3 | Optional, quarantined Steam-internals points (Quick Access tab, game-page section, library context menu, routes), driven by anchor packs; health-gated | yes | yes, may pause |

Plugin logic always runs in the host's sandbox (§5), never inside Steam and never as root: root work at run time is
an action of a reviewed type that `bathys-helper` runs after an administrator approved it (§12). Plugins describe
UI as declarative trees (§6); the host draws them on whichever surfaces are healthy on this device. A Decky fork's
React frontend makes its trees through the host's React renderer (§5.6), and its Python backend runs in a native
sandbox (§5.5).

Robustness label shown in the store, computed from the highest layer a plugin declares (§3.4):
"Runs outside Steam" (L0/L1), "Uses Steam's stable API" (L2), "May pause after Steam updates" (L3).

Goal 1 uses L0, L1 (Home), L2 and the L3 points Quick Access tab and game-page section, with L1 as their
fallback. It does not depend on the overlay, the web UI, remote access or the TUF catalog (§9.4).
In-game, the goal-1 surface is the L3 Quick Access tab: Home is a Steam shortcut and may not open while a game
runs (kit v1 checks this). If L3 is paused, in-game control needs the overlay with a user-bound trigger (§8.4).

## 1. Repository layout and ownership

```
crates/                      Rust workspace (edition 2021, MSRV = rust-version in the workspace Cargo.toml: 1.97, which
                             wasmtime 51 needs; rust-toolchain.toml pins the release toolchain)
  bathys-proto/              shared types: manifest, permissions, runtime protocol, UI tree, hostd API (MIT)
  bathys-runtime/            plugin runtime: QuickJS (rquickjs) program; target wasm32-wasip1 (shipping) + native (tests) (MIT)
  bathys-sandbox/            lib: launch one sandbox per plugin (bwrap + Landlock + seccomp); bin `bathys-sandbox`: wasmtime host for runtime.wasm and media.wasm; (Phase D) `--native`: the exec of a Python backend (§5.5)
  bathys-media/              program media.wasm (wasm32-wasip1): decodes and re-encodes plugin-supplied images (§5.1)
  bathys-steam/              L0 Steam integration (VDF, library, users, shortcuts, artwork, launch, running app, launch options, game files, restart helper) + CDP client/injector for L2/L3; plugin-callable.json (§7.2), compiled into hostd (empty in v1.1)
  bathys-system/             steamos-manager, power-profiles-daemon, logind and Hw1 provider clients, hardware bounds table, system info, sensors, power-conflict table, gamescope (atoms, action binding, looks), InputPlumber
  bathys-store/              package format (.bpk), TUF client, catalog, revocation, rollout, installed-plugin store; bin `bathys-catalog` (catalog admin)
  bathys-hostd/              bin `bathys-hostd`: daemon (lifecycle, broker, API server, consent, settings, media worker, shim injection)
  bathys-overlay/            bin `bathys-overlay`: native renderer (egui) for the Home and overlay windows
  bathys-doctor/             lib: device probes for `bathys doctor` and the tester kits (§10.1)
  bathys-cli/                bin `bathys`: admin/user CLI talking to hostd
  bathys-helper/             (Phase D) bin `bathys-helper`: runs approved root actions; action-types.json (§12)
packages/                    npm workspaces (Node 22, TypeScript 5, esbuild; ESM)
  sdk/                       @bathysphere/sdk            (MIT)  plugin API + UI builders + JSX runtime
  renderer/                  @bathysphere/renderer       (MIT)  web renderer for UI trees + gamepad/keyboard focus engine
  plugin-cli/                @bathysphere/plugin-cli     (MIT)  `bathys-plugin`: create, validate, build, pack, dev
  fake-host/                 @bathysphere/fake-host      (MIT)  host emulator for plugin tests and `bathys-plugin dev`
  codemod/                   @bathysphere/codemod        (MIT)  Decky plugin → Bathysphere skeleton + porting report (Phase D: report and manifest for a fork, §9.3)
  decky/                     @bathysphere/decky          (MIT)  (Phase D) React renderer and @decky/* stand-ins (§5.6); python/: backend bridge and decky stand-ins (§5.5)
  shim/                      @bathysphere/shim           (GPL)  L2 adapter + bootstrap injected into Steam; src/host-internal.json (§7.2)
  shim-l3/                   @bathysphere/shim-l3        (GPL)  L3 points and the in-Steam renderer (quarantined, health-gated)
apps/web/                    phone / desktop-browser UI served by hostd (GPL)
tools/compat-ci/             L2 contract builder, plugin-callable check, L3 anchor-pack check, Steam-build replay, shim lint (Python 3.11+)
tools/review/                catalog review pipeline: deterministic checks + LLM review (Node)
tools/port-check/            (Phase D) bin `bathys-port-check`: a Decky fork's porting report for its developer (§5.6; docs/porting-decky.md) (Node)
tools/hw-conformance/        Hw1 provider conformance suite: fake sysfs with kernel semantics, private system bus, fake logind, power-profiles-daemon and steamos-manager relay (Rust)
tools/device-probe/          bathys-probe.sh, probe kit v0 (§10.1)
store-template/              files for the separate catalog repository (CI workflows, layout, key ceremony)
template/                    plugin template (BSD-3-Clause)
examples/                    example plugins (BSD-3-Clause)
installer/                   user-level install.sh / uninstall.sh, systemd --user unit, bathys-verify-clean; (Phase D) install-helper.sh / uninstall-helper.sh
schemas/                     JSON Schemas generated from / checked against bathys-proto, and hw1.xml, the Hw1 D-Bus interface (MIT)
docs/spec/                   this specification
docs/consent-faq.md          the consent FAQ, written from the §4.1 catalogue
tools/decky-compat/          (Phase D) the compatibility metric over Decky's plugin database (§10.2)
```

Rules for all code:
- SPDX header on every source file (see `LICENSING.md` for which licence).
- No root, except `bathys-helper`, which runs only root actions an administrator approved, never plugin code (§12),
  and its `install-helper.sh` and `uninstall-helper.sh`, which the user runs with sudo (§9.4). Nothing else in this
  repository runs as root (uid 0), calls sudo, pkexec or a polkit admin action, or writes outside the user's home,
  `$XDG_RUNTIME_DIR` and `/tmp/bathys-*`. Hardware changes go only through the §11 backends: steamos-manager's
  public session-bus interfaces (served by steamos-manager or relayed to a remote), power-profiles-daemon holds,
  logind (reads and sleep signals) and the Hw1 provider interface (§11.5). Bathysphere itself never installs,
  updates or configures system packages (a reviewed §12 action type may, for a plugin, once an administrator
  approved it). A Hw1 provider is such a package: Bathysphere never ships, installs, updates or configures one, and
  §11.7 requires it to run as a dedicated non-root system user whose write access the kernel's file permissions
  limit to the files its own package grants, because any uid-0 process with a system-bus connection is root
  whatever its sandbox (polkit and systemd treat a uid-0 sender as privileged). No root or provider process (the
  helper included) reads anything from the catalog, a plugin package or the user's files, and the catalog can only
  narrow hardware authority (§9.1 `providers`). Bathysphere detects backends, reports them in health and may show
  the user the command to run (§3.2 `contributes.instructions`). Only hostd calls hardware backends. The Home app
  runs in an `app-steam-app*` scope, which newer steamos-manager builds refuse. Paths in `/tmp` are created only
  with `mkdtemp("/tmp/bathys-XXXXXXXX")` (mode 0700), checked to be owned by the user, and opened with
  `O_NOFOLLOW`; fixed names in `/tmp` are never used.
- Fail closed: if a check cannot run (no sandbox, bad signature, unknown permission), refuse.
- No telemetry, no network calls except those in `PRIVACY.md`.
- Tests run in CI without a Steam Deck: anything device-only is behind a trait with a fake.
- JSON Schema `$id`s are `https://raw.githubusercontent.com/Featherwolf/bathysphere/main/schemas/<file>`.
- bathys-proto tests read this file. Keep these formats: the §3.2 example is the first `json` block after
  the §3.2 heading; §3.3 permission rows start with the permission in a code span and have no `|` inside
  cells; the §5.2 lines that list the error codes, the invoke methods and the event names keep their
  leading words and stay where they are; the §5.3 and §8.2 code blocks (each `;`-separated entry starts
  with its name); in §6, only node-type rows start a table row with a code span.

## 2. Paths and processes

| What | Path |
|---|---|
| install prefix (user-level) | `~/.local/lib/bathysphere/` (`bin/`, `share/`); `BATHYS_PREFIX` overrides |
| runtime module | `$prefix/share/bathysphere/runtime.wasm` (`BATHYS_RUNTIME_WASM` overrides) |
| media module | `$prefix/share/bathysphere/media.wasm` (§5.1) |
| Python runtime | `$prefix/share/bathysphere/python/`: the pinned CPython build (§5.5), run as `python/bin/python3.14`, its standard library `python/lib/python314.zip`; `BATHYS_PYTHON` (absolute) names another interpreter, for tests and development |
| Decky bridge | `$prefix/share/bathysphere/decky/`: the backend bridge and the `decky` stand-ins, with precompiled `.pyc` (§5.5) |
| web UI assets | `$prefix/share/bathysphere/web/` |
| shim bundles | `$prefix/share/bathysphere/shim/shim.js`, `shim-l3.js` |
| L3 anchor packs | `$prefix/share/bathysphere/l3/`: `steamui-webpack.json` and `steamui-vite.json` (§7.3; no longer the v1 data packs `l3/<clstamp>.json`) |
| media groups | `$prefix/share/bathysphere/media-groups.json` (§3.2) |
| pinned TUF root | `$prefix/share/bathysphere/root.json` |
| data | `$XDG_DATA_HOME/bathysphere/` (default `~/.local/share/bathysphere/`) |
| installed plugins | `data/plugins/<id>/<version>/` (extracted, read-only after install); `data/plugins/<id>/current` -> symlink to the active version dir; `data/plugins/<id>/previous` -> symlink to the rollback target (§4); `data/plugins/<id>/.version-<version>.json` per installed version (where it came from and the `.bpk`'s SHA-256). Every other name in `data/plugins/<id>/` starts with a dot (records, staging dirs), so none can be a version directory's name |
| plugin storage | `data/plugin-data/<id>/` (`storage.json`, `secrets.bin`, `files/`; a backend's `decky/settings`, `decky/runtime` and `decky/logs`, §5.5) |
| root helper | `/var/lib/bathysphere-helper/` (root, 0700: `bathys-helper` (0700), `approvals.json`, `runs.log` and `runs.log.1`), `/run/bathysphere-helper.sock` (`$BATHYS_HOME/run/helper.sock` with `BATHYS_HOME`), `/run/bathysphere-helper/` (root, 0700: the runs' output, made by systemd while the helper runs), `/etc/systemd/system/bathysphere-helper.socket` (enabled: systemd links it into `sockets.target.wants/`) and `.service`, `/etc/pam.d/bathysphere-helper` (§12); written only by `install-helper.sh` and removed by `uninstall-helper.sh` (§9.4) |
| state | `$XDG_STATE_HOME/bathysphere/` (`state.json`: `enabled`, `granted`, `consented`, `consentedApi` (the host API version that asked each plugin's last accepted consent, Phase D, §7.2; left out when empty), `consentWords` (the revision of the consent words, §4.1, that asked it: `bathys_proto::CONSENT_WORDS`; left out when empty), `openUrlApprovals`, `homeAppid`, `settings` (host settings), `pluginSettings` (`{<plugin>: {<key>: value}}`, only values the user changed), `hardwareConfirms` (`{<plugin>: {version, knobs: [knob]}}`, §4), `suspended` (plugins suspended after 5 crashes, §4, or with a backend over its quota, §5.5) `shimCallsSuspended` (plugins whose `steam.call`/`steam.store.get` the crash breaker suspended, §4) and `pendingForgets` (plugins whose root-action approvals the helper has not forgotten yet, §12); the last five are left out when empty; a key outside these refuses the file; `hardware.json`: each plugin's hardware rules (§11.8); `remote-devices.json` (0600): paired devices, each token as its SHA-256 only (§8.5); `tuf/`; `logs/`: hostd's log and one per plugin, each ≤ 1 MiB with one rotation, §5.2; `runs.json` and `safe-mode`, §4; `remote-cert.pem` and `remote-key.pem`, 0600, §8.5) |
| secrets key | `state/secrets.key` (0600, 32 random bytes) |
| install manifest | `$XDG_STATE_HOME/bathysphere/install-manifest.json` (0600): every path the installer creates, recorded before the path is created, plus what hostd and `bathys home add|remove` record (§9.4); uninstall and verify-clean read it. Forms: a JSON array of entries (what a new file gets), an object whose `entries` member is that array (other members are kept), or one JSON object per line (also a single object alone; a writer writes each entry compactly on a line of its own). Empty text is an empty array. Entries: `{"dir": p}` (a folder, removed only with `rmdir`), `{"file": p}` or `{"path": p}` (a file or symbolic link), and `{"shortcut": <appid>}` (the Home shortcut, removed with `bathys home remove`). A `file` or `path` entry may carry `removeIf`: `"empty-steam-shortcuts"` (a `shortcuts.vdf` Bathysphere created, removed only while it holds no shortcuts) or `"unchanged"` with `sha256` (a file whose content Bathysphere wrote, removed only while its SHA-256 is still that one). A file with any other `removeIf` is never removed, and an object with none of these keys is kept and never acted on. A writer keeps the form it finds, never records a path twice, and replaces the file atomically (temporary file, fsync, rename), never through a symbolic link; no writer changes a file it cannot read in one of these forms. Uninstall and verify-clean refuse one they cannot decode exactly (invalid UTF-8, duplicate keys, a path, `removeIf` or `sha256` that is not a string). hostd and the CLI hold an exclusive `flock` on `state/install-manifest.lock` around each read-modify-rename (waiting until one holder has kept it 10 s: the writer that takes it sets the lock file's mtime, and a waiter counts from the last change); `install.sh` and `uninstall.sh` take no lock, so they write the manifest only while hostd is stopped |
| media cache | `$XDG_CACHE_HOME/bathysphere/media/<id>/` (default `~/.cache/…`): re-encoded images, at most 100 MiB per plugin, least recently used evicted first, deleted on uninstall |
| developer L3 packs | `data/l3/<id>.json` (only while `developerMode` is on, §7.3) |
| gamescope environment | `$XDG_RUNTIME_DIR/gamescope-environment` (read only, written by gamescope-session: `DISPLAY`, `GAMESCOPE_WAYLAND_DISPLAY`, `XAUTHORITY`; hostd, the doctor and bathys-system all take the path from bathys-proto `Paths`) |
| reports | `~/bathysphere-reports/` (doctor reports, §10.1; `<dir>/reports/` under `BATHYS_HOME`) |
| sockets | `$XDG_RUNTIME_DIR/bathysphere/hostd.sock` (0600, dir 0700) |
| TCP | `127.0.0.1:33771` HTTP+WebSocket for the web UI only. It is bound only while `web.enabled` (default false) or remote access (§8.5) is on; remote access adds `0.0.0.0:33772`, HTTPS only. The shim never uses TCP (§7.1). |
| token | `$XDG_RUNTIME_DIR/bathysphere/token` (0600), random 32 bytes hex, new each hostd start; used only by TCP clients |
| reserved names | Never create anything named `gamescope.*` or `gamescope-*` in `$XDG_RUNTIME_DIR`. CachyOS's gamescope-session `ExecStopPost` deletes them. |

Processes: `bathys-hostd` (one per user session; `systemd --user` unit `bathysphere-hostd.service`), one
`bathys-sandbox` per active plugin (child of hostd) and a native one for its backend (§5.5), at most one
`bathys-sandbox` running media.wasm (started on demand, stopped after 60 s idle), `bathys-overlay --mode home`
(started by Steam through the Home shortcut), `bathys-overlay --mode overlay` (started by hostd only when
triggered, §4), and `bathys-helper` (started by its socket, only when installed, §12), which runs each approved
action as a transient system service. All but the helper and those services run as the logged-in user.

The unit is `~/.config/systemd/user/bathysphere-hostd.service`:
`[Unit] Description=Bathysphere host`, `After=graphical-session.target`, `PartOf=graphical-session.target`,
`StartLimitIntervalSec=300`, `StartLimitBurst=6`; `[Service] Type=notify`,
`ExecStart=%h/.local/lib/bathysphere/bin/bathys-hostd`, `Restart=on-failure`, `RestartSec=2`; `[Install]
WantedBy=graphical-session.target`. hostd sends `READY=1` once its socket listens, so `systemctl start` (and the
installer) returns when `bathys` can reach it. Never `RequiredBy=` anything,
so a failing hostd cannot block Game Mode (hostd's own crash-loop rule is in §4 Safe mode). There is no
`EnvironmentFile`: hostd reads `%t/gamescope-environment` itself at start and whenever it changes, because Desktop
Mode has none and CachyOS deletes it at Game Mode stop. hostd parses its `KEY=VALUE` lines as data, without a
shell, and takes only `DISPLAY`, `GAMESCOPE_WAYLAND_DISPLAY` and `XAUTHORITY`; no other key reaches hostd's
environment or its children (overlay, systemd-run, bwrap). hostd is restarted on every Game/Desktop switch (logind
`KillUserProcesses`) and re-arms injection and the overlay each start.
The installer is POSIX sh and is run as `bash install.sh` (CachyOS defaults to fish). Binaries are static
`x86_64-unknown-linux-musl`, so one tarball serves SteamOS and CachyOS, except `bathys-overlay` (Home and overlay),
which links glibc (built against the oldest supported glibc, SteamOS's) because it loads GL drivers and libudev at
run time, `bathys-helper`, which links glibc and `libpam.so.0` (Linux-PAM 1.4 or later) the same way because
PAM loads its modules with `dlopen`, and the Python (§5.5), which needs glibc alone, within the same ceiling, because
plugins' C extensions are built for glibc.

All env/paths resolve through `bathys_proto::paths` so tests can point everything at a temp dir with
`BATHYS_HOME=<dir>` (data, state and runtime dirs become `<dir>/data/`, `<dir>/state/`, `<dir>/run/`; the
cache dir `<dir>/cache/`; the reports dir `<dir>/reports/`).

## 3. Plugin package and manifest

### 3.1 Package (`.bpk`)

A gzip-compressed tar (ustar) with these entries at the root (no leading `./` required, both accepted):

```
manifest.json      required
<main>             required (manifest `main`, default main.js): one ES2023 module, bundled, no imports (built by bathys-plugin build)
assets/            optional: only files ending in .png, .jpg, .jpeg, .webp, .json, .cube (3D LUT) or .txt (compared
                   exactly; any other file there, a ReShade .fx included, refuses the package at pack, catalog
                   intake and install); max 20 MiB total
i18n/<lang>.json   optional: string tables
README.md LICENSE CHANGELOG.md   README and LICENSE required for the catalog
(Phase D)          with manifest `backend` (§5.5), any other files the backend uses: `*.py`, py_modules/ (pure Python
                   and C extensions), data, a fork's plugin.json; executables only where `programs` names them
```

Extraction rules (bathys-store): regular files and directories only (no symlinks, hardlinks, devices),
no absolute paths or `..`, names `[A-Za-z0-9._/-]` of at most 256 bytes, at most 2,000 entries, 50 MiB
uncompressed (the decompressed tar stream, headers included), files written 0644 (a file `programs` names: 0755),
dirs 0755, then the version dir is made read-only (0555/0444). The package is exactly one gzip member with
nothing after it, and the tar reader refuses every construct tar implementations read differently
(bathys-store `package::tar`: v7 or mixed headers, a GNU header's non-zero prefix area, a pax `size` or `path`
that disagrees with the header, global pax headers, GNU long links, non-zero bytes after the end-of-archive
block). Two entries with the same path (also ASCII case-insensitively) or a file that is also a directory refuse
the package. `main` is UTF-8 without NUL.

### 3.2 manifest.json (v1)

`manifestVersion` stays 1. The v1.1 fields (`network` objects, `media`, `events`, `launchOptions`,
`homeRead`, `envRead`, `userUnits`, `systemRead`, `contributes.instructions`) are optional; a host that predates them
refuses them as unknown fields (fail closed). A plugin that uses any v1.1 field, method or node should
declare `api` `^1.1`. `contributes.themes` is reserved: a manifest that has it is refused in v1.1 (theming Steam's
own UI waits for its own design; a plugin's CSS for its own elements is §6.9).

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
  "api": "^1.1",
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
    "looks":              [{ "id": "warm", "title": "Warm", "lut": "assets/warm.cube" }],
    "instructions":       [{ "id": "battery-report", "title": "Battery health report", "admin": false,
                             "steps": [{ "text": "In Desktop Mode, open Konsole and run:", "command": "upower --dump" }] }]
  },
  "permissions": ["storage", "steam.apps.read", "network"],
  "network": ["api.example.com", { "host": "sync.example.com", "reason": "Sync notes between devices", "when": "sync" }],
  "media": { "images": ["@steam-media"] },
  "events": ["app.started"],
  "settings": [
    { "key": "showPlaytime", "type": "toggle", "label": "Show playtime", "default": true },
    { "key": "sync", "type": "toggle", "label": "Sync notes", "default": false },
    { "key": "fontSize", "type": "slider", "label": "Font size", "min": 10, "max": 24, "step": 1, "default": 14 },
    { "key": "mode", "type": "select", "label": "Mode", "options": [{"value":"a","label":"A"}], "default": "a" },
    { "key": "name", "type": "text", "label": "Name", "default": "" }
  ]
}
```

Fragment showing the scoped-read and launch-option fields (not a complete manifest):

```
"permissions": ["steam.apps.launchOptions", "fs.home.read", "session.env.read", "systemd.user.read", "fs.system.read"],
"launchOptions": { "vars": [{ "name": "XESS", "values": "^(0|1)$" }, { "name": "force_vk_vendor", "values": "^-1$" }],
                   "args": [{ "value": "-dx12" }] },
"homeRead": [".config/environment.d/50-xess-xmx.conf", ".cache/xess-xmx/driver-status"],
"envRead": ["VK_DRIVER_FILES"],
"userUnits": ["xess-xmx-check.service"],
"systemRead": ["/var/lib/oxp3-tool/status.json", "/proc/cmdline"]
```

Validation (bathys-proto `Manifest::parse` + `validate`, mirrored in `schemas/manifest.schema.json`;
`bathys-plugin validate`, tools/review and `@bathysphere/fake-host` run that validator compiled to wasm
(`packages/plugin-cli` builds `dist/bathys-proto.wasm`; `BATHYS_PROTO_WASM` names another copy), not a
JavaScript copy, so Rust `regex` syntax, the control-character set and the Unicode rules for `name` and
`authors` are checked the same way at pack, at review and at install; tools/review fails closed without the
wasm build, with a high `manifest.proto-unavailable` finding):
- Top level: one object, at most 256 KiB as compact JSON, holding only the fields of this section plus
  `$schema` (a string, ignored). Unknown fields at any level are errors.
- `manifestVersion`: the number 1. `id`: reverse-DNS, `^[a-z0-9]+(\.[a-z0-9-]+){2,}$`, max 128 chars;
  `io.github.featherwolf.bathysphere` and every id below it are reserved for Bathysphere's own dialogs.
  `version`: semver 2.0, ≤ 64 chars. `api`: semver range ≤ 64 chars that must include the host API version
  `1.2.0`; a range that does not is reported as `incompatible` and the package is refused.
- `name` 1–64 chars, `description` 1–300 chars. These, `authors`, every title, label, `reason` and
  instruction step `text` hold no control characters (Conventions) and are not blank. A `name` that, after
  NFKC and case folding, contains `bathysphere` or `valve` or is exactly `steam` is refused. So is a look-alike:
  the same test runs on UTS #39 skeletons (confusables.txt, Unicode 15.1) with combining marks removed, so
  `vaIve`, `Ѕteam` with a Cyrillic `Ѕ` and `Bàthysphere` are refused. A `name` meets the UTS #39 Highly
  Restrictive profile: one script (Common and Inherited code points go with any), or Latin with Han and
  Hiragana and Katakana, Latin with Han and Bopomofo, or Latin with Han and Hangul.
- `authors` ≤ 16 entries of 1–64 chars. An entry is refused when it contains `bathysphere`, is exactly `steam`
  or has a word `valve` (look-alikes included, as for `name`; `Valverde` is a word of its own), or when one of
  its blank-separated words fails the Highly Restrictive profile. `categories` ≤ 8, unique,
  `^[a-z0-9][a-z0-9-]{0,31}$`. `license`: 1–64 of `[A-Za-z0-9.+:() -]` (an SPDX expression). `source`: an `https://` URL ≤ 512 chars.
- Package paths: `^SEG(/SEG)*$` with `SEG` = `[A-Za-z0-9_-][A-Za-z0-9._-]*` (so no absolute paths, no `.` or
  `..`, no hidden or empty segments), ≤ 256 chars, and the file must exist (checked at pack and install).
  `main` (default `main.js`) ends in `.js`. `icon` and contribution `icon` are under `assets/` and end in
  `.png`, `.jpg`, `.jpeg` or `.webp`; `lut` ends in `.cube`; all under `assets/`.
- Contribution ids `^[a-z0-9][a-z0-9-]{0,47}$`, unique per kind. Max 8 per kind (`instructions`: 24). Titles
  and labels 1–64 chars. `contributes.background`: boolean.
- `network`: at most 16 entries, each an exact hostname string or
  `{"host": <hostname>, "reason"?: string, "when"?: string}`. Hostname: lowercase, at least two labels,
  each `[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?`, the last label starting with a letter (so no IP literals),
  ≤ 253 chars, no `*`, no port, no trailing dot, and not `localhost` or ending in `.localhost`, `.local`,
  `.internal`, `.lan`, `.localdomain` or `.home.arpa`. Hosts are unique across entries. `reason` 1–120
  chars. `when`: the key of a `toggle` setting of this manifest. Non-empty `network` requires permission
  `network`. A host with `when` is shown and consented at install. While that toggle is false, `net.fetch` to
  the host returns `EPERM`, and if the host is also a `media.images` hostname its images are not fetched (the
  renderer draws the placeholder). A toggle with no stored value has its `default`. A `when` host that is a
  member of a media group the manifest lists is refused (the group would load it while the toggle is off).
- `media` (optional): `{"images"?: [...], "video"?: [...]}`, each at most 16 unique entries; an entry is
  a hostname (rules above) or a host-maintained group. v1.1 has one group, `@steam-media`; it counts as
  one entry. Its members (Valve's media hosts) ship with hostd in `media-groups.json`
  (`{"schema": "bathysphere.media-groups/1", "groups": {"@steam-media": [hosts]}}`), are shown at consent,
  and change only with hostd releases, which do not re-ask consent. hostd uses the same members everywhere (the
  consent prompt, the web UI's CSP, the remote sources it keeps in delivered trees and richText, and the hosts it
  fetches for `/media/` and the shims); without a readable `media-groups.json` it uses the
  v1.1 members: the 25 hosts
  `{shared,cdn,video,clan,store}.{akamai.,fastly.,cloudflare.,edgecast.,}steamstatic.com`, plus
  `steamcdn-a.akamaihd.net` and `steamstore-a.akamaihd.net`. In v1.1 `video` may contain only
  `@steam-media`. Remote sources of `image`, `video`, `mediaGallery` and `richText` must be on these hosts
  (§6.4). A `media` hostname entry (anything other than a host group) requires permission `network`, and the
  `network` entries plus the distinct non-group `media` hostnames number at most 16. The consent prompt lists
  these hosts beside the `network` hosts (§4, §4.1). `@steam-media` alone needs
  no permission.
- `events` (optional): at most 16 unique event names from §5.2 that hostd delivers even when the sandbox is
  stopped, starting it for them. Each name's permission (§5.2 table) must be in `permissions`.
- `launchOptions` (optional; required by and requires permission `steam.apps.launchOptions`):
  `{"vars"?: [...], "args"?: [...]}` with at least one entry in total.
  - `vars`: at most 16 `{"name", "values"}`, names unique. `name` must be a key of the host's
    launch-variable allowlist, bathys-proto's `V1_1_LAUNCH_VARS` (exported as `launchVars` in
    `schemas/gen/proto-tables.json` and as `schemas/fixtures/allowlists/launch-vars.json`, `{"schema":
    "bathysphere.launch-vars/1", "vars": {"<NAME>": {"reason", "values"?}}}`), compared exactly. The list is
    curated and reviewed by a maintainer, ships with hostd (compiled in), and may narrow `values` with its own regex. v1.1 holds the
    variables OXP3Deck needs: `XESS`, `XESS_FG`, `XESS_LOG`, `MESA`, `force_vk_vendor`, `FSR`, `FSR_FG`,
    `WINEDLLOVERRIDES` and `DXVK_CONFIG`. A CI check refuses any key of that file matching (ASCII
    case-insensitive) `^(LD_|BASH_|PYTHON|PERL|RUBY|NODE_|GIO_|GTK_|QT_|XDG_|DBUS_|STEAM_|PRESSURE_VESSEL_|__EGL_|__GLX_|LIBGL_|GST_|MANGOHUD|PROTON_LOG|PROTON_REMOTE_DEBUG|DOTNET_|COMPLUS_|CORECLR_|MONO_|MALLOC_|VK_LOADER_|VKBASALT|LUA_INIT)`,
    `^(PATH|HOME|SHELL|ENV|IFS|TMPDIR|DISPLAY|WAYLAND_DISPLAY|XAUTHORITY|WINEDEBUG|WINEDLLPATH|WINEPREFIX|WINELOADER|WINESERVER|GCONV_PATH|LOCPATH|GLIBC_TUNABLES|SDL_DYNAMIC_API|JAVA_TOOL_OPTIONS|_JAVA_OPTIONS|JDK_JAVA_OPTIONS|VK_INSTANCE_LAYERS|ENABLE_VKBASALT)$`
    or `^VK_(ICD_FILENAMES|DRIVER_FILES|ADD_DRIVER_FILES|LAYER_PATH|ADD_LAYER_PATH|IMPLICIT_LAYER_PATH|EXPLICIT_LAYER_PATH)$`.
    `values`: an anchored regex (starts with `^`, ends with `$`) ≤ 256 chars of printable ASCII in the Rust
    `regex` crate syntax. hostd and tools/review compile it as `^(?:` + values + `)$` (the whole value must
    match) with `RegexBuilder::size_limit(1 MiB)`; a pattern that fails to compile under that limit invalidates
    the manifest. Every value hostd writes must match the manifest's `values`, the allowlist entry's `values`
    (if any) and `^[A-Za-z0-9_.,:=+@^-]{1,128}$`, so no value can contain space, tab, newline or any of
    `` ;&|$<>`\"'()%/~*?[]{}#! ``. tools/review rejects a `values` regex that can match any character outside
    that set.
  - `args`: at most 8 `{"value"}`, `value` `^-[A-Za-z0-9_.=-]{1,32}$`, unique.
- `homeRead` (optional; required by and requires `fs.home.read`): at most 8 unique exact paths relative to
  `$HOME`, each `.config/`, `.cache/` or `.local/share/` followed by `SEG(/SEG)*` (package-path segments),
  ≤ 256 chars. Refused at or below (whole segments, ASCII case-insensitive): `.local/share/keyrings`,
  `.local/share/kwalletd`, `.local/share/Steam`, `.local/share/bathysphere`, `.cache/bathysphere`,
  `.config/bathysphere`, `.config/chromium`, `.config/google-chrome`, `.config/BraveSoftware`, `.config/vivaldi`,
  `.config/opera`, `.config/microsoft-edge`, `.cache/mozilla`, `.config/gh`, `.config/rclone`, `.config/heroic`,
  `.config/legendary`, `.config/lutris`, `.local/share/lutris`, `.config/sunshine`,
  `.config/Moonlight Game Streaming Project`, `.config/chiaki`, `.config/kdeconnect`, `.config/discord`,
  `.config/obs-studio`, `.local/share/PrismLauncher`, `.local/share/TelegramDesktop`, `.config/keepassxc`,
  `.config/Bitwarden`, `.config/1Password`, `.config/filezilla`, `.config/remmina`, `.local/share/remmina`,
  `.local/share/klipper`, `.config/Code`, `.config/VSCodium`, `.cache/chromium`, `.cache/google-chrome`,
  `.cache/BraveSoftware`, `.config/syncthing`, `.local/state/syncthing`, `.config/gcloud`, `.config/Nextcloud`,
  `.config/Slack`, `.config/Signal`, `.config/Element`, `.local/share/heroic`. Also refused when any segment
  matches, ASCII case-insensitively,
  `token|secret|passw|credential|cookie|auth|session|wallet|keyring|\.pem$|\.key$|^id_[a-z0-9]+|(^|[^a-z])keys?([^a-z]|$)`,
  or is `fish_history` or `recently-used.xbel`. `.ssh`, `.gnupg` and `.steam` are outside the allowed prefixes
  (`.local/state/syncthing` guards a later widening). No globs.
- `envRead` (optional; required by and requires `session.env.read`): at most 16 unique names
  `^[A-Z_][A-Z0-9_]{0,63}$`; none containing `TOKEN`, `SECRET`, `PASSWORD`, `PASSWD`, `COOKIE`, `CREDENTIAL`,
  `PRIVATE`, `APIKEY` or `AUTH`; none with a `_`-separated part equal to `KEY`, `KEYS`, `PASS`, `PWD`, `PIN`,
  `OTP`, `SESSION`, `SID`, `DSN`, `CERT` or `PROXY`; none ending in `_URL` or `_URI`; and none of
  `SSH_AUTH_SOCK`, `GPG_AGENT_INFO`, `KRB5CCNAME`, `PWD`, `OLDPWD` (lowercase proxy variables are already
  excluded by the name pattern).
- `userUnits` (optional; required by and requires `systemd.user.read`): at most 16 unique unit names
  `^[A-Za-z0-9:_.@-]{1,240}\.(service|socket|timer|path|target|mount)$`.
- `systemRead` (optional; Phase H; required by and requires `fs.system.read`): at most 8 unique exact absolute
  paths, each `/proc/cmdline` or one of `/etc/`, `/usr/share/`, `/var/lib/`, `/run/` followed by `SEG(/SEG)*`
  (package-path segments), ≤ 256 chars. Never allowed at or below (whole segments): `/etc/shadow`,
  `/etc/gshadow`, `/etc/sudoers`, `/etc/sudoers.d`, `/etc/ssh`, `/etc/NetworkManager`, `/etc/wireguard`,
  `/var/lib/polkit-1`, `/var/lib/NetworkManager`, `/var/lib/iwd`, `/var/lib/bluetooth`, `/var/lib/systemd`,
  `/run/user`, `/etc/machine-id`, `/var/lib/dbus/machine-id`, `/var/lib/AccountsService`, `/run/NetworkManager`,
  `/run/media`; also refused when any segment matches the `homeRead` secret-name pattern. No globs. In both
  lists a listed segment also matches when `-`, `_`, `.` or `~` and anything follow it (`/etc/shadow-`,
  `.config/google-chrome-beta`, `.config/chromium.bak`, `recently-used.xbel~`): case-insensitively for
  `homeRead`, exactly for `systemRead`.
- `contributes.instructions` (optional, at most 24): `{"id", "title", "admin": bool, "steps"}`. `steps`:
  1–12 of `{"text", "command"?, "url"?, "sha256"?}`; `text` 1–500 chars; `command` 1 B–1 KiB of printable
  ASCII (0x20–0x7E); `url` an `https://` URL ≤ 512 chars of printable ASCII (IDNs as punycode); `sha256` 64
  lowercase hex, only together with `url`. hostd splits each command into shell words: quote removal;
  unquoted `;`, `&`, `|`, `(` and `)` (also doubled, and `|&`) end a simple command; a redirection (`<`, `>`,
  `>>`, `>|`, `<>`, `<<`, `<<<`, `<&`, `>&`, `&>` or `&>>`, with a file-descriptor number written right before
  it) and the word after it, its target, do not; a command substitution (`` `…` ``, `$(…)`) or process
  substitution (`<(…)`, `>(…)`) stays part of its word, and its contents are checked as a command of their own
  (`$((…))` arithmetic is not). A command with an unclosed quote or substitution, or a trailing backslash, is
  refused. Words are compared after quote removal, by basename. hostd refuses the package (`admin must be
  true`) when `admin` is false and a word, or a part of a word between blanks, quotes, `=` and the operator
  characters, is `sudo`, `sudoedit`, `pkexec`, `doas`, `run0`, `su`, `kdesu`, `kdesudo`, `gksu`, `gksudo`,
  `passwd`, `pkcon`, `rpm-ostree`, `ujust`, `steamos-readonly` or `frzr`; or a simple command runs `flatpak`
  with `--system`, or with the subcommand (its first word after `flatpak` that is not an option or the value of
  `--installation`) `install`, `update`, `upgrade`, `uninstall`, `remove`, `mask`, `pin`, `repair`,
  `override`, `make-current`, `remote-add`, `remote-modify` or `remote-delete` and no `--user`; runs
  `systemctl`, `systemd-run` or `busctl` without `--user` before any `--` (busctl's default is the system bus,
  so read-only calls count too, as with `systemctl status`); runs `machinectl` with a word `shell` or `login`;
  or runs `gdbus`, `dbus-send`, `qdbus`, `qdbus6`, `qdbus-qt5` or `qdbus-qt6` with `--system`, `-y`,
  `--address`, `-a`, `--bus` or `--peer` (alone or followed by `=…`; `-y` and `-a` also inside a cluster of
  short options such as `-ya`), since a bus address can be the system bus's; or a command word is built by
  expansion, so the host cannot see what it runs: it contains `$`, a backtick, `{`, `*`, `?` or `[` (the
  commands `[` and `[[` excepted), or the replacement string that `xargs` or `parallel` `-I R`, `-iR` or
  `--replace=R` names. Command words are: the first word of each simple command that is not a `NAME=value`
  assignment or a redirection, after any `{`, `!`, `if`, `then`, `elif`, `else`, `do`, `while` or `until`;
  the command a wrapper runs, which is the first word after the wrapper's options, their arguments, its
  operands (`timeout`'s duration, `chrt`'s priority, `taskset`'s mask, `flock`'s lock file) and `env`'s
  `NAME=value` words, for the wrappers `env`, `exec`, `command` (not `command -v` or `-V`, which runs nothing),
  `builtin`, `nohup`, `nice`, `ionice`, `chrt`, `taskset`, `time`, `timeout`, `stdbuf`, `setsid`, `flock`,
  `xargs`, `parallel`, `busybox`, `unbuffer`, `systemd-run`, `firejail`, `gamemoderun`, `mangohud`,
  `prime-run`, `strace`, `systemd-inhibit` and `flatpak-spawn`; the command after `find`'s `-exec`,
  `-execdir`, `-ok` or `-okdir`; and the command words of command strings, which are checked like the command
  itself: the `-c` string of `sh`, `bash`, `zsh`, `fish` or `dash` (and `fish --command`), `env -S`,
  `flock … -c`, `script -c`, the operands of `eval` and `watch`, and each `alias` value. `parallel` without a
  command (it runs its input lines), a shell's `-c` without its string, a command string that cannot be
  parsed, and substitutions or command strings nested more than 8 deep count too. hostd marks a step
  `runsCode` (a second red banner, "Downloads or runs code") when its command contains `|` followed by `sh`,
  `bash`, `zsh`, `fish`, `dash` or `python*`, or contains `eval`, `$(`, a backtick, `<(`, `>(`, `base64 -d`,
  `base64 --decode`, ` -c `, or a redirection that writes (`>`, `>>`, `>|`, `>&`, `&>`, `&>>`, with or
  without a file-descriptor number) into `~/.*`, `~/.config/autostart` or `~/.config/systemd` (also spelled
  `$HOME/…` or `${HOME}/…`), or cannot be parsed. A pipe is `|` or `|&`; the program after it may follow
  `NAME=value` words, and when it is one of the wrappers above or `sudo`, `doas`, `pkexec`, `run0`, `su` or
  `script`, a shell anywhere among its words up to the next operator counts (`| sudo -u root bash`,
  `| xargs sh`). These checks run in hostd at install for every package, local ones included. The word lists
  above summarise bathys-proto's `manifest::instructions` module, whose cases are
  `schemas/fixtures/instructions/cases.json`; tools/review repeats the checks, and every JavaScript port of
  the rule (tools/review's, and `@bathysphere/renderer`'s for the two banners) must give bathys-proto's answer
  on every case in that file (their tests compare them with bathys-proto built for wasm). The strings are
  static, from the package: the host shows them byte for byte as a "Run this yourself" card (§8.3) with Copy
  buttons and a red "Administrator command" banner when `admin` is true. The host never runs, edits or fills
  them in. Instructions imply L1 and need no permission.
- `permissions`: only the names in §3.3, unique; unknown names are an error. `network` with no `network` entry
  and no `media` hostname is valid, but `bathys-plugin validate` and tools/review warn about it
  (`permission.network-unused`): the consent prompt would ask for access the plugin cannot use. `tier` is
  reserved and must be absent or `"sandboxed"`.
- `settings`: max 32; `key` `^[a-zA-Z][a-zA-Z0-9_]{0,31}$`, unique; `type` toggle, slider, select or text;
  `label` 1–64 chars; every setting has a `default` of its type. select: 1–64 options with unique string
  `value`s and labels 1–64 chars, `default` one of the values. slider: `step` > 0, `min` < `max`, `default`
  in [`min`, `max`]. text: `default` ≤ 1,024 chars.
- Phase D fields (they need `api` `^1.2`: with a range that includes host API `1.1.0`, each is a
  `dependency` issue):
  - `backend`: package path of the Python backend's entry file, ending `.py` (a Decky fork's `main.py`, §5.5).
  - `programs` (requires `backend`): at most 16 unique programs the backend may run as the user inside its
    sandbox (§5.5): `/usr/bin/` or `bin/` (package programs, built by the catalog, §9.3) followed by
    package-path segments, ≤ 256 chars. `backend` and the `bin/` programs must exist in the package.
  - `actions`: at most 16 root actions `{"id", "title", "type", "params"}` (§12): `id` unique,
    `^[a-z0-9][a-z0-9-]{0,47}$`; `title` as a title; `type` an action type of `action-types.json`, `params`
    exactly that type's parameters, each matching its rule. That file is GPL (§12), so bathys-proto (MIT) checks only
    this shape (`type` matches `^[a-z0-9]+(\.[a-z0-9-]+)+$`, `params` is an object of strings and numbers);
    hostd checks `type` (`ENOTSUP` for a type it does not ship) and `params` (`EINVAL`) against it, and tools/review
    against its copy of it (a test keeps the two equal), all but the path check's root ownership, which needs the
    device.
  - `steamWrites` (requires `steam.shim`): at most 32 `{"method", "background"?}`, the plugin-callable writes
    (§7.2) the plugin calls, `method` a unique `Namespace.Method` name of a write (neither a read by the §7.2 name
    rule nor `Register*`) that is not on the §7.2 never-list; `background: true` lets that write run without a user
    action or open surface. hostd's consent shows each write with its entry's reviewed `reason`, and a package that
    names a write the plugin-callable list does not hold as a write is refused with `ENOTSUP` naming it, on every path
    that admits a package (a local file, the catalog, an update; §7.2).
  - `upstream`: `{"repo", "commit"}`, the Decky plugin this package is a fork of: `repo` an `https://` URL
    ≤ 512 chars, `commit` 40 lowercase hex (§9.3).
  - `contributes.routes`: at most 8 `{"id", "title", "path"}`, full pages in Steam (§7.3); `path` is the route
    the frontend registers (`routerHook.addRoute`), `^/[A-Za-z0-9/:._-]{1,127}$`, unique, with no `.` or `..`
    segment and a first segment that is neither a parameter (`:name`) nor `bathysphere` (§5.6 says which opens when a
    route's path is also a Steam page's). A `:name` segment matches one non-empty segment of the path
    `ui.navigate` is given, and its value reaches the page as the route ctx's `params` (§5.2).
  - `contributes.storePageSections`: at most 8 `{"id", "title", "position"?}`, sections on a game's page in Steam's
    store (§7.4); `position` is `topLeft`, `topCenter`, `topRight`, `bottomLeft`, `bottomCenter` (the default) or
    `bottomRight`. Like `routes`, it needs an `api` range without host API 1.1.0.
  - `look`: `"bathysphere"`, §6 trees everywhere, or `"elements"`, element trees and the plugin's
    CSS inside Steam (§6.8, §6.9) and in its store-page sections (§7.4), and §6 trees elsewhere; default `"elements"` with `upstream` (a Decky fork), else
    `"bathysphere"`. It is not a consent field.
  ```
  "backend": "main.py",
  "programs": ["/usr/bin/ffprobe", "bin/hrir-convert"],
  "actions": [{ "id": "ntp-on", "title": "Set the clock automatically", "type": "time.ntp-on", "params": {} }],
  "upstream": { "repo": "https://github.com/alice/battery-notes-decky", "commit": "0123456789abcdef0123456789abcdef01234567" }
  ```
- `contributes.instructions`, `admin` ones included, stay for one-off setup the user runs by hand (installing
  packages); root work at run time is a root action (§12).
- An update that adds a permission, or changes `network`, `media`, `events`, `contributes.background`,
  `launchOptions`, `homeRead`, `envRead`, `userUnits`, `systemRead`, `contributes.instructions` or (Phase D)
  `backend`, `programs`, `actions`, `steamWrites` or `contributes.routes`, needs new consent (§4). These are the
  consent fields.

### 3.3 Permissions (v1)

Names are stable across v1.x; v1.1 adds the twelve rows from `steam.apps.launchOptions` on (`system.sensors` among
them; the last four in Phase H, §11), host API 1.2.0 the last four (`steam.storage`, `steam.movies`, `system.bluetooth`, `steam.home`), and v1.1 extends `system.info`, `system.performance` and `system.battery`; Phase H adds `packageW` to
`system.sensors`.

| Permission | Methods it allows (§5.3) | Layer | Notes |
|---|---|---|---|
| (none needed) | `log`, `timers`, `plugin.info`, `plugin.asset.read`, `settings.get`, `events.subscribe`, `steam.texts.get`, `ui.refresh`, `ui.confirm`, `ui.details`, `ui.modal.open`, `ui.modal.close`, `system.hardware.release`, `ui.navigate`, `ui.styles`, `ui.ref`, `backend.call`, `actions.run` | – | always allowed; each event still needs its own permission (§5.2); `system.hardware.release` releases only the plugin's own leases; (Phase D) `backend.call` needs manifest `backend` and `actions.run` a declared action (else `EPERM`) |
| `storage` | `storage.get/set/delete/keys` | L1 | JSON values, one value ≤ 512 KiB, 1 MiB quota per plugin |
| `secrets` | `secrets.get/set/delete` | L1 | encrypted at rest (XChaCha20-Poly1305, key file `state/secrets.key` 0600); values never logged |
| `files.plugin` | `fs.read/write/list/delete/stat` | L1 | under the plugin's files dir only; 50 MiB quota, net.fetch saveTo files included |
| `notifications` | `toasts.show` | L1 | rate-limited 1/s, 10/min |
| `network` | `net.fetch` | L1 | https only; hosts in manifest `network` and non-group `media` entries only, §5.4, §6.4; ≤ 8 in flight |
| `steam.apps.read` | `steam.apps.list/library/details/current` | L0 (files; the running app from L2 game-session notifications when healthy; `library` L2 only) | Home's shortcut is never an app (§8.3); `library` only after consent asked by a 1.2.0 host |
| `steam.apps.launch` | `steam.apps.launch` | L0 (`steam://rungameid/`) | user-initiated only; 1 per 30 s; never non-Steam shortcuts (§5.3) |
| `steam.user.read` | `steam.user.current` | L0 (loginusers.vdf) | persona name + SteamID64 |
| `steam.artwork` | `steam.artwork.set/reset` | L0 (userdata grid folder) | png/jpg ≤ 10 MiB from the package or `files/`, re-encoded to PNG by the media worker; only for kinds grid, hero, logo, icon, wide |
| `system.info` | `system.info`, `system.hardware.get` | L0 | model, board, OS, kernel, per-plugin boot id, battery; hardware backends, provider status and knob owners (§11) |
| `system.performance` | `system.tdp.get/set`, `system.gpu.get/set`, `system.gpu.powerProfile.get/set`, `system.profile.get/set`, `system.cpuBoost.get/set`, `system.cpuGovernor.get/set`, `system.energy.get/set`, `system.boost.get/set`, `system.power.conflicts` | L0 (steamos-manager, power-profiles-daemon, Hw1 provider) | set methods need an open surface of the plugin, ≤ 2/s each, 1 in flight; inside the backend's range and hostd's device table, never clamped; read back after every write; governor, energy and boost are leased (§4); conflicts from a host table |
| `system.battery` | `system.chargeLimit.get/set`, `system.chargeBehaviour.get/set` | L0 (steamos-manager, Hw1 provider) | set ≤ 1 per 10 s and needs an open surface; behaviour `auto` or `inhibit-charge-awake` only and leased; host confirm before the first non-auto behaviour and the first limit below 80 (§4) |
| `display.looks` | `display.look.set/clear` | L0 (gamescope) | only the plugin's own looks assets, parsed and re-serialised by hostd; suspended while host UI is shown (§5.3) |
| `clipboard.write` | `clipboard.write` | L1 | user-initiated only (§5.3); text ≤ 64 KiB |
| `steam.shim` | `steam.call`, `steam.store.get`, `steam.unregister` | L2 | only methods and store members on the host's plugin-callable allowlist (§7.2), each also needing its entry's permission; 10 calls/s and 2 in flight; (Phase D) a write only as manifest `steamWrites` allow |
| `steam.apps.launchOptions` | `steam.apps.launchOptions.get/set` | L2 (get falls back to L0 localconfig.vdf) | reads the full launch options of every Steam game; writes only manifest-declared vars (from the host's launch-variable allowlist) and args; never non-Steam shortcuts; the host parses and rewrites with its own parser; refused while the app runs; read back after write |
| `steam.gamefiles.read` | `steam.gamefiles.find/stat/read/fileVersion` | L0 | the app's install dir and compatdata pfx only, never the prefix's `drive_c/users/` or registry files; regular files; openat2 RESOLVE_BENEATH and RESOLVE_NO_SYMLINKS; read ≤ 256 KiB; find depth ≤ 10 and ≤ 20,000 entries, 1 in flight; PE version parsed by the host |
| `steam.shortcuts.read` | none of its own: adds the shortcut field to steam.apps.details results and shortcuts to steam.apps.list | L0 (shortcuts.vdf) | exe, startDir and launchOptions of every non-Steam shortcut |
| `fs.home.read` | `fs.home.read/stat` | L0 | manifest homeRead paths only; files ≤ 512 KiB; no symlinks |
| `session.env.read` | `session.env.read` | L0 | declared envRead names only |
| `systemd.user.read` | `systemd.user.units` | L0 | declared userUnits only, read-only |
| `system.sensors` | `system.sensors.read` | L0 | world-readable hwmon, power_supply, GPU and CPU thermal_throttle sysfs files only; ≤ 2 calls/s; no energy counters, except `packageW` from the Hw1 provider with `system.power.advanced` |
| `ui.openUrl` | `ui.openUrl` | L1 | https only; one call per user action; host confirm (§5.3); never steam:, file: or javascript: |
| `system.power.advanced` | `system.epp.get/set`, `system.cpuLimits.get/set`, `system.socBalance.get/set`, `system.gpu.range.get/set`; adds the packageW field to system.sensors.read results | L0 (Hw1 provider) | `ENOTSUP` without a recognised provider; bounds are the provider's intersected with hostd's table; epp is `ENOTSUP` while power-profiles-daemon runs; leased; set methods need an open surface |
| `system.fan` | `system.fan.get/set` | L0 (steamos-manager FanControl1, Hw1 provider) | modes from the backend only; leased; host confirm before the first non-default mode; the provider returns the fan to its default on its own safety rules (§11.7) |
| `system.profiles` | `system.profiles.get/set/clear` | L0 | rules hostd applies on app, power-source, battery-level and resume changes (§11.8); only knobs whose own permission is granted; never Steam-owned knobs |
| `fs.system.read` | `fs.system.read/stat` | L0 | manifest systemRead paths only; world-readable regular files ≤ 512 KiB; no symlinks |
| `steam.storage` | `steam.storage.usage/clear` | L0 (`steamapps/shadercache` and `compatdata` of every library) | sizes per app; a clear needs a user action and a host confirm naming the games and sizes, with a warning about saves for compatibility data; never a running game's (§5.3) |
| `steam.movies` | `steam.movies.set/reset` | L0 (`config/uioverrides/movies`) | webm ≤ 50 MiB from the package, `files/` or the Decky backend's `runtime` dir, not re-encoded; the user's own movie saved first, `reset` restores it (§5.3) |
| `system.bluetooth` | `system.bluetooth.get/set/connect` | L0 (BlueZ) | paired devices only; set and connect need an open surface; never pairs, scans, trusts, blocks, removes or renames a device (§5.3, §11.2) |
| `steam.home` | `steam.home.suggest/clear` | L3 (the `homeSuggestion` point, §7.3) | one game of the library, the last one set wins; a line of at most 80 characters |

`steam.shortcuts.read` only widens other methods' results (shortcuts in `steam.apps.list`, the `shortcut` field
of `steam.apps.details`), and `system.power.advanced` also adds `packageW` to `system.sensors.read`;
bathys-proto's `caps::WIDENS` lists both (`widens` in `schemas/gen/proto-tables.json`). Tools that report unused
permissions count a call to a widened method as use of the permission.

Not in v1.1: `system.reboot`, `steam.apps.compatTool.set`, `steam.compattools.read`, `system.which`.
Privileged hardware features not in v1.1: fan curves, lights (RGB), SMT and core control, and plugin-driven
automatic hardware writes other than system.profiles rules. Never offered: undervolt or curve optimiser,
thermal-limit changes, RAPL PL4 and time windows, raw EC, port, memory, MSR, SMU, ACPI-call or PCI access,
kernel arguments, boot loaders and firmware settings (§11.9).

Layers a plugin declares = the base layer of each requested permission (the first layer in its Layer
cell) ∪ the layers its contributions imply: `panels`, `commands`, `settings`, `instructions` → L1; `looks`
→ L0; `quickAccessTabs`, `gamePageSections`, `libraryContextMenu` (and Phase D `routes`, `storePageSections`) → L3. Phase D adds
no permission of its own (a §7.2 entry may): `backend.call` and `actions.run` need none (a `backend` or a
declared action is the grant), and a backend reaches only what the permissions above, `programs` and `actions`
grant, plus its own Decky dirs (§5.5). The declared
set also includes L2 when manifest `events` lists `gamePage.opened`, and whenever L3 is declared (shim-l3 needs the shim). The host
may serve a method from another layer than its base (`steam.apps.current` from L2 game-session notifications
when the shim is healthy, `steam.apps.launchOptions.get` from L0); that never changes the declared set or the
robustness label. `events.subscribe` with `gamePage.opened` when L2 is not declared → `EPERM`. The base-layer
check (`EPERM` for a method whose base layer the plugin did not declare) otherwise holds by construction;
hostd still asserts it.

### 3.4 Robustness label

`bathys_proto::layers::robustness(&Manifest) -> Robustness`: `OutsideSteam` if the highest declared layer
is L0/L1, `StableApi` if L2, `MayPause` if L3 (JSON `"outsideSteam"`, `"stableApi"`, `"mayPause"`). Store
and UI show the three plain-word labels from §0 plus live status per surface on this device: `works`,
`paused` (layer unhealthy on this Steam build), `unavailable` (not on this device).
Game-page sections and Quick Access tabs also appear on L1 (the plugin's page in Home, the overlay and the
web UI) with the same tree, so an L3 pause never hides a plugin's whole UI.

## 4. hostd responsibilities

- **Registry & lifecycle**: install (from the catalog via TUF, or a local `.bpk` while `developerMode` is on),
  enable/disable, update, rollback to the newest installed version older than the current one (rolling back again
  goes to an older version still, never back to the newer one), uninstall (removes the plugin's grants and
  consent records; keeps its data, setting values and log unless `purge`). Rollback is
  refused (`EPERM`) when that version is revoked, and it needs consent when that version's consent fields (§3.2)
  differ from what is granted now. A sandbox starts lazily: a surface opened (including an L3 mount), a command or
  menu run, an event named in manifest `events`, or `background: true` at session start. Runtime subscriptions
  (`events.subscribe`) never start a stopped sandbox. A sandbox stops after 60 s with no open surface, modal or
  host dialog, no pending broker call or invoke, and no `background` (Phase D: pending broker calls, `backend.call`
  included, no longer count, nor do pending `backend.event` and `steam.callback` invokes, which only the plugin's own
  backend and registrations cause and which hostd sends only while the sandbox runs for another reason, dropping them
  otherwise; the stop ends both sandboxes and fails them with `ETIMEDOUT`, and the end of a run ends its Steam
  registrations and drops their callbacks still waiting for the plugin's rate, which never keep a sandbox running
  either, §7.2). Timers do not keep a sandbox running; plugins that need a
  periodic job set `background: true`. Crash → restart with backoff 1 s, 5 s, 30 s; 5 crashes in 10 minutes → plugin
  is suspended and the user is told. While a restart waits, each open
  instance shows a host card "<name> stopped unexpectedly and restarts in <n> s."; at suspension it shows "<name>
  stopped after repeated crashes and was turned off. Turn it on again on its page in Bathysphere Home." and closes.
  A runtime protocol violation (§5.2) and no `ready` within 10 s count as a crash; a timed-out invoke does not. So
  do a backend's crash, protocol violation and missing `ready` (§5.5), each ending both sandboxes as one crash.
  Manifest events for a starting sandbox wait in a queue of at most 64 (the oldest is dropped).
- **Broker** (§5.3): every runtime call is checked against granted permissions and declared layers,
  rate-limited (token bucket 50/s, burst 200, per plugin; per-method limits in §5.3), executed, and logged
  at debug level as `{method, plugin id, duration, result code}` only. Params and results are never logged,
  and neither are `ui.event` values from `textField {secret: true}`.
- **Consent**: permissions are granted at install/update in a consent prompt shown only in host windows outside
  Steam (Home or overlay, connected over the unix socket with peer-credential check) or the CLI (`bathys install`,
  `update apply`, `plugins rollback` and `consent answer`: on an interactive terminal, or unattended with pins,
  below). Web clients can start a catalog install but never answer it; remote devices (§8.5) and the shim can do
  neither. The prompt shows: name, id, version, authors, robustness label; each permission in plain words; under
  "Can contact these servers", each `network` host with its `reason` and, for a `when` host, the setting that gates
  it (also next to that host under media: every renderer, the CLI included, says on a line of its own that its
  images load only while that setting is on), plus every non-group `media` host; media groups with every member;
  the events that start the plugin; "Runs in the background whenever Game Mode starts" when
  `contributes.background` is true; launch-option vars with their value patterns, and args; "Can read the launch
  options of all your games (they may contain passwords or addresses)" with `steam.apps.launchOptions`; "Can read
  the program, folder and launch options of all your non-Steam shortcuts" with `steam.shortcuts.read`; homeRead
  paths; envRead names; userUnits; systemRead paths; each hardware permission with this device's envelope from
  hostd's bounds table (for example "Change boost power between the sustained limit and 52 W"); with
  `system.profiles`, "Can change boost, energy mode, CPU limits, SoC balance, GPU range, fan and charging pause
  automatically when a game starts or stops, the charger is plugged or unplugged, the battery falls below a level,
  or the device wakes"; instruction titles, with administrator and "Downloads or runs code" ones marked. From host
  API 1.2.0 every line comes from the §4.1 catalogue, which also words the Phase D fields (`backend`, `programs`,
  `actions`, `steamWrites` with each entry's reviewed `reason`, `contributes.routes`, `upstream`). Consent is all
  or nothing. An update that adds a permission or changes a consent field (§3.2) needs new consent; until then the
  old version stays and runs. A local (`source: "file"`) install or update always shows the full prompt, even when
  no consent field changed. The prompt is marked "Local package, not from the catalog" and shows the package's
  SHA-256. A local package replacing a catalog-installed plugin, or the reverse, starts with empty plugin data
  (`storage`, `secrets`, `files/`, a backend's Decky dirs), no openUrl approvals, no root-action approvals (§12),
  no remembered hardware confirms and none of the old package's hardware rules (§11.8: removed as on uninstall,
  their leases ended) unless the user ticks "Keep this plugin's data" (`consent.answer` `keepData`), which keeps
  all of them. Prompts are drawn above all plugin content. They open with focus on "Don't allow" and ignore all
  input for the first 1 s; "Allow" takes effect only after the user has moved focus to it, so a plain A press on
  arrival does nothing. The CLI prints every plugin-supplied string with code points outside printable ASCII
  escaped as `\u{…}`, and never writes ESC raw. hostd enforces the input delay itself: a `consent.answer` with
  `accept: true` within 1 s of the request is refused with `EBUSY`, and the request stays pending. On a terminal
  the CLI throws away input typed during the first second and allows only when the user types `allow`. Unattended
  (scripts, tester kits) it allows only with `--yes`, `--accept-permissions` naming exactly the requested
  permissions (`none` for none) and a pin of the whole request: `--accept-consent <digest>` or, for a local
  package, `--accept-sha256 <sha256>` (which fixes every consent field). The consent digest is the lowercase hex
  SHA-256 of the request's compact JSON as bathys-proto's `ConsentRequest` serialises it, with `consentId` set to
  `""` and `plugin.icon` left out; the CLI prints it under every prompt and in `bathys consent list`. Every pin
  given must match, else the CLI does not allow (exit 4). It sends an unattended accept no sooner than 1.1 s after
  the request, and once more a second later if hostd still answers `EBUSY`. When the command's own op created the
  request (`install`, `update apply`, `plugins rollback`) and the request is not allowed, the CLI answers it with
  `accept: false`. `bathys consent list` shows the pending requests (`consent.pending`); `bathys consent answer
  <consentId>` answers one with the same prompt and rules (a refused command line leaves it pending), and `bathys
  consent decline <consentId>` declines it. Run-time confirms, also drawn only by the host: the `ui.openUrl` sheet
  (§5.3); the L2 debug-port notice before `layers.l2` turns on, with the warnings of the Shim bullet; the hardware
  confirms (below); the root-action approval (§12).
- **Revocation**: on each catalog refresh (and at start), revoked versions are disabled immediately and the
  user is told; a revocation also covers a local package with the same id and version, and hostd asks the
  helper to forget the plugin's root-action approvals (§12). revocations.json `providers` entries (§9.1), and
  hostd's shipped known-bad provider table, make
  hostd stop using that Hw1 provider version and show its removal card; the catalog can add entries but never
  remove shipped ones.
- **Hardware leases** (Phase H): the knobs `governor`, `energy`, `boost`, `epp`, `cpuLimits`, `socBalance`,
  `gpuRange`, `fan` and `chargeBehaviour` have at most one owning plugin. A successful set or an accepted
  `system.profiles` rule takes the lease; another plugin's set fails with `EBUSY` naming the holder until the user
  moves the lease in Home's Hardware page. A lease ends on `system.hardware.release`, disable, uninstall,
  revocation, crash suspension, loss of the knob's permission, the user's Release, safe mode or hostd shutdown;
  hostd then asks the backend to restore the knob (the provider's `Release`, power-profiles-daemon
  `ReleaseProfile`, or for `governor` and a steamos-manager fan the value recorded before the plugin's first
  write, written only if the knob still holds the plugin's last value). Steam-owned knobs (`tdp`, `gpu`,
  `gpuPowerProfile`, `profile`, `cpuBoost`, `chargeLimit`) have no lease: a plugin changes them only from an open
  surface, the last writer wins, and hostd never re-asserts them.
- **Hardware confirms and indicator** (Phase H): drawn only in Home or the overlay, never in Steam; focus on
  Cancel; input ignored for 1 s; they state the exact effect and how it is undone (for example "The fan returns
  to Auto at 90 °C, before sleep and when OXP3 Deck stops"), and plugins cannot fill them in. Needed once per
  plugin version for the first non-default fan mode, the first charge behaviour other than `auto` and the first
  charge limit below 80; remembered in `state.json` until the user resets it in Home or the provider reports a
  safety revert (`reverted-temperature` or `reverted-sensor`, §11.5) while that plugin held the knob. A call
  that needs one while no Home or overlay surface of the plugin is open fails with `EBUSY` ("confirm in
  Bathysphere Home"). In-envelope volatile knobs need no per-call confirm. Home's Hardware page shows each knob's backend, owner, lease holder,
  override state and last read-back, the provider's name, version and state, and Release, Take control, Move
  lease and Reset confirm actions. Consent and confirms are not a boundary against same-uid processes, which
  can call a backend directly; the provider's envelope is that boundary (§11.1).
- **Safe mode**: `bathys-hostd --safe`, `bathys safe-mode on` or Home's "Restart Bathysphere in safe mode" (both
  through the trusted op `safemode.set`, which writes `state/safe-mode` and restarts hostd in place, the same
  process to systemd: no `STOPPING=1`, and the new hostd sends `READY=1` again; `off` removes the file;
  while hostd is stopped, `bathys safe-mode on|off` writes or removes the file itself), or 3 abnormal hostd exits
  within 5 minutes (hostd records each start and each clean exit in `state/runs.json`) each start hostd with all
  plugins disabled and `layers.l2`/`layers.l3` treated as off until a trusted client clears safe mode. Safe mode
  makes no hardware writes, applies no hardware rules and releases every hardware lease at start.
- **Health**: per layer `ok | degraded | off | unavailable`, with reasons, plus the fields of the §8.2
  `health` result: isolation and kernel probes, Steam build and uptime, hardware interfaces, debug-flag
  owner, CDP bind address, listener owner, origin check and other CDP users, the short-session tracker's line
  count, L3 anchor pack and point status, safe mode; per hardware knob: backend, owning bus name, lease holder,
  co-writers, override state and last read-back; the Hw1 provider's name, version, API, state and grant status;
  unauthenticated daemons present (PowerStation, hhd).
- **Shim**: only when the user turned L2 (and optionally L3) on. Trusted clients show the debug-port notice
  first. Ensure Steam's debug flag file exists (`~/.steam/steam/.cef-enable-remote-debugging`, or
  `~/.var/app/com.valvesoftware.Steam/data/Steam/` for Flatpak Steam; created by us only after the notice and
  recorded in the install manifest, §9.4; removed when L2 turns off if we created it and Decky is absent; made
  again within 30 s if something deletes it while L2 is on). A flag hostd creates takes effect at Steam's next
  start; hostd restarts Steam only under the restart rule
  below. Before connecting, hostd checks that the `127.0.0.1:8080` listener's socket inode belongs to a
  `steamwebhelper` process of hostd's uid (via `/proc/net/tcp*` and `/proc/<pid>/fd`); otherwise it does not
  connect and health reports `cdp.bind: "foreign"`. After opening the injection's WebSocket, and before sending
  anything on it, hostd finds the far end of its connection in `/proc/net/tcp` and `/proc/net/tcp6` (the
  established socket whose local address is the connection's peer address and whose remote address is hostd's
  end; IPv4-mapped IPv6 addresses compare as IPv4); a process the check found owning the listener must hold it,
  else hostd closes the connection and L2 is unavailable with `injection failed: the DevTools connection is not
  held by the checked Steam process`. Once per Steam start it opens a DevTools WebSocket with
  `Origin: http://example.invalid` and closes it at once; `cdp.originCheck` is true when Steam refused it. The
  debug-port notice warns when the origin check is false ("web pages you open could control Steam while this
  is on") and when port 8080 listens on a non-loopback address. hostd finds the `SharedJSContext` target
  (§7.1 matching rule), injects `shim.js` (and `shim-l3.js` if L3 is on and an anchor pack applies to the build)
  over CDP (§7.1), and re-injects when the target reloads (poll `/json` every 2 s while Steam runs) or its
  execution context is destroyed. Other CDP clients may be attached (Decky, other tools' helpers): never
  assume exclusive use, never call `RestartJSContext` or kill steamwebhelper, re-inject after another client
  reloads the target, and use only the `Runtime` domain.
- **Crash breaker**: if SharedJSContext reloads, or Steam's main process exits, within 60 s after an injection
  twice within 10 minutes, hostd turns `layers.l3` off. A third time, it turns `layers.l2` off. Such a loss
  counts only when Steam's main process had run for at least 2 minutes at the injection, or hostd could not
  find it then: Steam reloads SharedJSContext by itself while it starts, and people quit Steam soon after
  starting it (e.g. to install), so a crash loop at Steam's start is caught once Steam is 2 minutes old. hostd
  reads Steam's age once, at the injection, and logs it with whether the loss counted. A restart hostd made
  never counts. While a layer is off because the breaker turned it off since hostd started (L3 too, when it
  turns L2 off), its health reason is "turned off by the crash breaker: Steam's UI reloaded twice soon after
  Bathysphere connected (hostd.log has the times)" instead of "turned off in settings", until its setting is
  turned on again. Each
  trip also suspends `steam.call` and `steam.store.get` for one plugin: the one whose request of those methods
  was in flight when the injection was lost (the latest started, when several were), else the one that last
  sent such a request to the shim during the lost injection; a registration a new injection gets again (§7.2)
  counts as its plugin's request. A call refused before it reached the shim is never blamed; with no plugin to
  blame, none is suspended. The suspension also ends the plugin's Steam registrations (§7.2), so no injection
  registers them again. The suspension persists (`state.json`
  `shimCallsSuspended`) until the user re-enables them on its plugin page ("Re-enable Steam functions", which
  sends `plugin.enable` for the already enabled plugin); `plugins.list` shows it as `shimCallsSuspended`. hostd
  does not re-inject until a trusted client turns the layer back on, and it tells the user in Home.
- **Steam restart rule**: hostd restarts Steam only when (1) the user asked in a host window (Home, overlay
  or CLI: `bathys steam restart`, op `steam.restart`; when a condition below fails, hostd answers `EBUSY`
  naming it, and the CLI prints it and exits 4), (2) Steam's main process has run for at least 90 s, (3)
  `/tmp/steamos-short-session-tracker` is absent or empty, and (4) no game is running, or the user confirmed a
  host dialog that names the running game and says it will be closed. It uses `systemctl --user restart
  steam-launcher.service` when that unit is active (it runs Steam in Game Mode), and otherwise answers `ENOTSUP`
  and asks the user to restart Steam themselves (in Game Mode, Desktop Mode and back). It never creates `~/.config/inhibit-short-session-tracker`, never edits the tracker and never
  kills steamwebhelper. A refused restart fails with `EBUSY` and says which condition failed. Health
  reports the tracker line count.
- **Overlay**: built, with no trigger by default. hostd starts `bathys-overlay --mode overlay --overlay-slot
  <steam|external>` (§8.3) in a gamescope session only on `bathys overlay toggle`, the `overlay.*` ops (Home,
  web UI) or a chord the user bound (§8.4), and keeps it hidden after first use for fast re-open. hostd stops it
  when hostd stops; if hostd crashes, the overlay hides at once and exits by itself 2 s after losing hostd (15 s
  when it never connected), and hostd starts a new one when it is next needed. Goal 1 does not depend on it.
- **Web UI**: the TCP listener (§2) is bound only while `web.enabled` or `remote.enabled` is true and is
  closed within 1 s after both turn false.
- **CLI** (`bathys`): a word that is a negative number (`-5`, `-0.5`, `-.5`) is a value, never an option; `--`
  still ends the options. `bathys plugins settings <id>` lists a plugin's settings (`plugins.list` `settings`
  and `plugin.settings.get`; a value the user never changed shows its `default`), `… <id> <key>` prints one,
  and `… <id> <key> <value>` sets one with `plugin.settings.set` (toggle `on`/`off`, slider a number, select
  and text the text itself), checked by hostd's rule.
- Settings in `state.json` (`settings` object), with defaults: `catalogUrl` (null; `https://`, `file:///`
  absolute without `..`, or `http://` on 127.0.0.1, localhost or [::1]), `autoUpdate` (true), `layers.l2`
  (false), `layers.l3` (false; true requires `layers.l2`, and turning `layers.l2` off turns `layers.l3`
  off), `web.enabled` (false), `remote.enabled` (false), `developerMode` (false), `overlay.chord` (null: the
  overlay has no chord until the user binds one, §8.4), `rollout.installSeed` (64 lowercase hex = 32
  random bytes, generated locally at first start, read-only, never sent anywhere and left out of
  `settings.get`). Trusted clients only: `catalogUrl`, `layers.*`, `web.*`, `remote.*`, `developerMode`,
  `overlay.chord`. `developerMode` allows `install.start {source: "file"}` and developer L3 packs (§7.3); it
  relaxes neither isolation (§5.1) nor consent.

### 4.1 Consent catalogue (host API 1.2.0)

Every line of a consent prompt (§4), an admin-action approval (§12) and the Decky import offer (§5.5) comes from
one catalogue, `crates/bathys-proto/consent-lines.json` (`bathysphere.consent-lines/1`), compiled into bathys-proto
and exported as `consentLines` in `schemas/gen/proto-tables.json`. hostd sends a prompt as an ordered list of
`{id, values}`, `values` holding a string or a list of strings for each placeholder of the line and nothing else,
and hostd, Home, the overlay, the web UI and the CLI show each entry's line with its values and nothing else. A
value is shown verbatim and escaped (as §4's CLI rule); the only plugin-supplied text in a line is the plugin's name
and the values it names (hosts, paths, names, programs, action and page titles), so a `network` host's `reason` is not
shown. Each entry has a stable id, one plain-language line of at most 60 characters besides its values, with no jargon
("admin", never root; no sandbox, CDP, native code or syscall), and FAQ text: what it allows, why a plugin might need
it, and what Bathysphere still prevents. Each line has a "What does this mean?" link to its FAQ entry: Home and the
overlay show the entry's text (not served yet: they show only what leaving the `keep.data` choice off means), the web
UI links each line to its section of `docs/consent-faq.md`, and the CLI prints its anchor (`#<id>`) beside the line
and the FAQ's address once; until the website is live that address is
`https://github.com/Featherwolf/bathysphere/blob/main/docs/consent-faq.md`. `docs/consent-faq.md`, one section per
entry with the id as its anchor, is written from the catalogue by bathys-proto's table export (a test fails when it is
stale), ships with the docs and goes on the website when it is live. Until host API 1.2.0, §4's v1.1 wording
stays. The run-time confirms (§5.3 openUrl sheet, §4 hardware confirms, the debug-port notice) come from the
catalogue too. A consent prompt shows the `source.*` and `fork.*` lines, then `prompt.can` and one line per
permission, each starting with a verb, and, when a local package replaces a catalog-installed plugin or the reverse,
the `keep.data` choice (§4); an approval (§12), the import offer (§5.5) and the run-time confirms show their own
lines. hostd builds a prompt's lines with bathys-proto's `consent::prompt`, in the catalogue's order, from the
manifest and this device's hardware envelope: `starts.events` names the events in plain words; `network.when` and
`media.when` name the setting by its label, a line for each setting; `media` lists the media hosts that are no
`network` host; `launch.vars` gives each variable as `NAME=pattern`, and `fs.home.read` each path with `~/`; an
instruction is listed under `instructions.admin` when it is an admin one and under `instructions.code` when it
downloads or runs code, else under `instructions`; each hardware permission is followed by this device's `hw.*` lines,
or `hw.none` (`system.profiles` by none when its rules can run here). The debug-port notice adds
`notice.debugPort.web` when the origin check is false and `notice.debugPort.network` when port 8080 listens on a
non-loopback address (§4 Shim). Each `actions` value is an
action's title with its type's description and values in parentheses, `Title (description)` (host-written, as in
`approval.admin`, §12). The `routes` line lists each route's title, in the manifest's order. In
`hw.cpuLimits`, `{min}` is the lowest cap the plugin may set (`maxPerfPctMin`) and `{max}` the highest minimum speed
while plugged in (50, §5.3 `system.cpuLimits.set`). Draft lines (`{…}` are the values):

| id | Line |
|---|---|
| `source.local` | From a file, not from the catalog. Fingerprint: {sha256} |
| `source.replaces` | Replaces the copy you installed from {source} |
| `keep.data` | Keep this plugin's data, approvals and hardware rules |
| `fork.catalog` | Based on the Decky plugin {repo} |
| `fork.local` | Says it is based on {repo} (not checked) |
| `prompt.can` | {plugin} can: |
| `starts.events` | Start by itself when: {events} |
| `background` | Run in the background whenever Game Mode starts |
| `backend` | Run a background program on this device |
| `programs` | Start these programs, with no more access than itself: {programs} |
| `storage` | Save its own settings and data |
| `secrets` | Save passwords and keys, encrypted on this device |
| `files.plugin` | Read and write files in its own folder |
| `network` | Connect to these servers: {hosts} |
| `network.when` | Connect only while “{setting}” is on: {hosts} |
| `media` | Connect to these servers and show their pictures: {hosts} |
| `media.group` | Show pictures and videos from {group}: {hosts} |
| `media.when` | Load pictures only while “{setting}” is on: {hosts} |
| `notifications` | Show notifications |
| `clipboard.write` | Copy text when you press its buttons |
| `ui.openUrl` | Offer to open web pages, which you confirm |
| `display.looks` | Apply its own color filters to the screen |
| `steam.apps.read` | See your Steam library and the game you play |
| `steam.apps.launch` | Start games when you press its buttons |
| `steam.user.read` | See your Steam account name and ID |
| `steam.artwork` | Change artwork in your Steam library |
| `steam.storage` | Clear Steam's shader cache and game data, which you confirm |
| `steam.movies` | Change Steam's startup and suspend animations |
| `system.bluetooth` | Turn Bluetooth on or off and connect your paired devices |
| `steam.home` | Suggest a game on Steam's home screen |
| `steam.shim` | Use some of Steam's own functions |
| `steam.apps.launchOptions` | Read all your games' launch options (may hold passwords) |
| `launch.vars` | Set these launch options: {vars} |
| `launch.args` | Add these launch options: {args} |
| `steam.gamefiles.read` | Read the files of your installed games |
| `steam.shortcuts.read` | See the programs and options of your non-Steam games |
| `steam.writes` | Make these changes in Steam: {changes} |
| `steam.writes.background` | Make these changes in Steam while its panel is closed: {changes} |
| `routes` | Add these pages to Steam: {pages} |
| `system.info` | See your device model, system and battery level |
| `system.sensors` | Read temperatures, fan speed and power use |
| `fs.home.read` | Read these files in your home folder: {paths} |
| `fs.system.read` | Read these system files: {paths} |
| `session.env.read` | Read these system variables: {names} |
| `systemd.user.read` | See whether these services run: {units} |
| `system.performance` | Change power and speed settings |
| `system.power.advanced` | Change advanced CPU and GPU power settings |
| `system.battery` | Change how the battery charges |
| `system.fan` | Change the fan mode |
| `system.profiles` | Switch power settings by itself (games, charger, battery) |
| `hw.tdp` | Set the power limit: {min} to {max} W |
| `hw.gpu.level` | Set the GPU level: {levels} |
| `hw.gpu.clock` | Set the GPU speed: {min} to {max} MHz |
| `hw.gpu.profile` | Set the GPU power profile |
| `hw.profile` | Set the performance profile: {profiles} |
| `hw.cpuBoost` | Turn CPU boost on or off |
| `hw.governor` | Change how the CPU picks its speed |
| `hw.energy` | Use power-saver or performance mode until it is done |
| `hw.boost` | Boost power up to {max} W |
| `hw.epp` | Set the CPU energy preference |
| `hw.cpuLimits` | Cap CPU speed (down to {min} %); minimum up to {max} % plugged in |
| `hw.socBalance` | Set the CPU and GPU power balance: {min} to {max} |
| `hw.gpuRange` | Set the GPU speed range: {min} to {max} MHz |
| `hw.packageW` | Read the CPU's power use |
| `hw.chargeLimit` | Stop charging at {min} % to {max} % |
| `hw.chargeBehaviour` | Pause charging while the device is on |
| `hw.fan.control` | Switch the fan between SteamOS and the device |
| `hw.fan` | Set the fan mode: {modes} (back to auto {when}) |
| `hw.none` | Not available on this device |
| `instructions` | Show steps you run yourself: {titles} |
| `instructions.admin` | Show admin steps you run yourself: {titles} |
| `instructions.code` | Show steps that download or run code: {titles} |
| `actions` | Ask to run these admin actions: {actions} |
| `actions.repeat` | Run approved admin actions again without asking |
| `approval.admin` | Runs as admin on this device: {action} |
| `approval.password` | Enter your password to allow it (admins only) |
| `approval.no-password` | No password yet? Set one in Desktop Mode first |
| `approval.everyone` | Also allow it for everyone else on this device |
| `import.decky` | Import your settings from the Decky plugin {name} |
| `confirm.openUrl` | Open this web page? {url} |
| `confirm.hardware` | Allow changes like this from now on? {change} |
| `notice.debugPort` | Lets programs on this device control Steam |
| `notice.debugPort.web` | Web pages you open could also control Steam while this is on |
| `notice.debugPort.network` | Other devices on your network could also control Steam |

## 5. Sandbox, runtime and broker

### 5.1 Sandbox (bathys-sandbox)

One sandbox process per active plugin (Phase D: a second one for its backend, §5.5). Launch: lib
`bathys_sandbox::spawn(&SandboxSpec)`, which is `spawn_with(&SandboxSpec, &SpawnOptions::default())` (options:
the bwrap binary, the scope runner, a 5 s wait for the isolation line, probe results, `--require-landlock`),
`-> Result<SandboxChild, SpawnError>`. Spawn from a long-lived thread: bwrap's `--die-with-parent` and the exec's
`PR_SET_PDEATHSIG` fire when the spawning thread exits.

```rust
pub struct SandboxSpec {
    pub plugin_dir: PathBuf,     // extracted, read-only package dir -> /plugin (media worker: an empty dir)
    pub runtime_wasm: PathBuf,   // -> /app/runtime.wasm (media worker: media.wasm)
    pub exec: PathBuf,           // the bathys-sandbox binary -> /app/bathys-sandbox
    pub memory_limit_mb: u32,    // default 64 (wasm linear memory cap); media worker 192
    pub isolation: Isolation,    // Full (bwrap+seccomp, plus Landlock when present) | NoBwrap (landlock+seccomp) ; never None
    pub precompiled: Option<Precompiled>, // {path, sha256}: a .cwasm hostd wrote -> /app/runtime.cwasm, loaded only if the hash matches
    pub kind: SandboxKind,       // Plugin (§5.2 protocol) | Media (media framing, below)
}
pub struct SandboxChild { pub stdin: ChildStdin, pub stdout: ChildStdout, pub stderr: ChildStderr, child: Child, pub report: IsolationReport }
pub struct IsolationReport { pub bwrap: bool, pub landlock_abi: Option<u32>, pub seccomp: bool, pub cgroup: bool, pub reason: Option<String> }
```

- hostd spawns every sandbox with only fds 0–2 open (plus the selftest token pipe in selftest runs, and in
  native mode the descriptors bwrap binds).
- **Full**: `bwrap --unshare-all --unshare-user --die-with-parent --new-session --clearenv --cap-drop ALL
  [--disable-userns] --ro-bind <exec> /app/bathys-sandbox --ro-bind <runtime.wasm> /app/runtime.wasm
  [--ro-bind <cwasm> /app/runtime.cwasm] --ro-bind <plugin_dir> /plugin [--ro-bind <lib> <lib> …] --proc /proc
  --dev /dev --tmpfs /tmp --chdir / --` (`--disable-userns` with bwrap 0.8 or newer; library binds only for a
  dynamically linked exec, exactly what its loader's `--list` prints; static is preferred: build for
  `x86_64-unknown-linux-musl` when available).
  No network namespace access (`--unshare-net` via `--unshare-all`), no `/run`, no `/home`, no X11/Wayland/D-Bus sockets.
- **NoBwrap** (bwrap missing or blocked): same exec, started directly with host paths, an empty environment and
  `setsid()`, same Landlock (read only the module files and the package dir) + seccomp; health shows "reduced
  isolation". Without namespaces, Landlock does not hide path metadata (`statx` tells whether a host path
  exists), and only seccomp (no `socket`) keeps the exec from path sockets.
- Inside, before loading any wasm, `bathys-sandbox` reads the selftest token if one is expected, calls
  `close_range(3, ~0U, 0)`, clears its environment, sets `PR_SET_PDEATHSIG(SIGKILL)`, with `--bwrap` checks that it
  is in a new user namespace, sets `PR_SET_NO_NEW_PRIVS`, drops every capability (bounding, ambient, effective,
  permitted, inheritable; checked with `capget`), applies Landlock (best ABI available, read-only `/app` and
  `/plugin`, nothing else; with `--require-landlock` a missing Landlock aborts), then its seccomp allowlist filter
  (kill process on violation). The allowlist is fixed in bathys-sandbox and never includes: `io_uring_setup`,
  `io_uring_enter`, `io_uring_register`, `socket`, `socketpair`, `connect`, `bind`, `kill`, `tkill` and `tgkill`
  (so an `abort()` ends in `SIGSYS`), `fcntl` `F_SETOWN`, `F_SETSIG` and `F_SETLEASE`, `pidfd_open`, `pidfd_getfd`,
  `pidfd_send_signal`, `ioctl` `TIOCSTI` or `TIOCLINUX`, `clone3` (fails with `ENOSYS`), `clone` with namespace
  flags, `execve`, `execveat`, `open_by_handle_at`, `mount`, `umount2`, `unshare`, `setns`, `fsopen`, `fsconfig`,
  `fsmount`, `move_mount`, `open_tree`, `personality`, `ptrace`, `process_vm_readv`, `process_vm_writev`, `bpf`,
  `perf_event_open`, `userfaultfd`, `keyctl`, `add_key`, `request_key`. `--selftest escape` checks each of them.
- Before choosing Full, hostd probes and records in `IsolationReport.reason`:
  `/proc/sys/kernel/unprivileged_userns_clone` (if present), AppArmor `apparmor_restrict_unprivileged_userns`
  (if AppArmor is active), whether `/sys/kernel/security/lsm` lists `landlock`, and the Landlock ABI
  (`landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION)`).
- Landlock: hostd sets `--require-landlock` whenever the probe found Landlock (in `/sys/kernel/security/lsm` or by
  the ABI syscall), and always for NoBwrap. NoBwrap without Landlock is never started. Full without Landlock (bwrap
  + seccomp) is allowed: `Full` with `landlock_abi: None` is legal and health shows "reduced isolation (no
  Landlock)". If neither bwrap nor Landlock works, hostd refuses to start sandboxes (fail closed). No setting
  overrides this.
- Each sandbox runs in its own `systemd-run --user --scope` with `MemoryMax` = `memory_limit_mb` + 64M
  (plugins 128M, media worker 256M), `MemorySwapMax=0`, `CPUQuota=50%`, `CPUWeight=20` and `IOWeight=20`. If
  the user manager refuses, the sandbox still starts, `cgroup` is false and health shows "no cgroup limits";
  hostd then bounds a plugin sandbox's CPU use itself: every second it reads the CPU time of the sandbox's
  processes (`/proc/<pid>/stat`, the launched process and its descendants) and ends one that used more than
  the quota's share (50% of one core) over the last 30 s, a crash (§4) whose end reason says so. The media
  worker has no such guard yet. Hitting `MemoryMax` kills the sandbox, which counts as a crash. Kit v1 checks
  these limits on each device (§10.1).
- The exec's first stderr line is `BATHYS-ISOLATION {"bwrap":..,"landlock_abi":..,"seccomp":..}`; hostd adds
  `cgroup` and `reason` and shows the `IsolationReport` in health.
- **Media worker**: hostd decodes and re-encodes every plugin-supplied raster image (§6.4: remote, `asset:`
  and `data:` sources, icons, artwork) in a sandbox of the same kind running `media.wasm`. Input: bytes hostd
  fetched or read (≤ 10 MiB), type sniffed from the bytes (PNG, JPEG, WebP, AVIF, GIF; anything else is
  refused). Output: PNG when the source has alpha or hostd asked for PNG, else WebP (lossy, quality 90); first
  frame only; at most 4096×4096 (larger sources are refused); all metadata stripped (EXIF, XMP, ICC after
  conversion to sRGB, text chunks). Each image is decoded in a fresh wasm instance (new Store and linear
  memory from the precompiled module); no state survives between images. Each image gets at most 2 s of CPU
  time on the wasm thread and at most 10 s of wall time, counted from the end of its frame; a trap or timeout
  means the renderer draws the placeholder. hostd waits up to 15 s from sending a frame before it treats the
  worker as wedged (killed, counted as a crash).
- Media framing (not the §5.2 protocol): hostd writes frames to the worker's stdin. A frame is a u8 request
  (0 = PNG if alpha else WebP, 1 = PNG), a u32 LE length, then that many bytes (one image, ≤ 10 MiB).
  bathys-sandbox in media mode runs each frame in a fresh instance of media.wasm, which writes one result: u8
  status (0 ok, 1 refused, 2 error), u8 format (0 PNG, 1 WebP), u16 LE width, u16 LE height, u32 LE length, then
  the encoded bytes. One image at a time. A frame over 10 MiB or a malformed header kills the worker. Output is
  ≤ 6 MiB: if an encoding is larger, the worker halves both dimensions and encodes again, up to 3 times, and
  otherwise returns status 1.
- `bathys-sandbox --selftest escape|alloc=<n>|spin=<s>` is accepted only with a per-run token from hostd
  (passed on a pipe, never in argv or the environment); hostd never passes it in a plugin launch. Without a
  valid token the exec exits 64.
- **Native mode** (Phase D, a Python backend, §5.5): `bathys-sandbox --native` isolates itself as above (fds,
  `no_new_privs`, every capability dropped, Landlock, then seccomp) and `execve`s the pinned interpreter with an
  empty environment; no wasm runs. A backend starts only with Full isolation, Landlock and its scope; otherwise
  hostd does not start it, and health and Home say what is missing ("Python backends need bubblewrap", "… need
  Landlock", "no cgroup limits: Python backends off"): the plugin runs without its backend, its `backend.call`
  answers `ENOTSUP` with those words, and health's `isolation.reason` ends with them, after the id of the plugin
  whose backend did not start, until a backend starts. So it goes when the interpreter or the bridge is not
  installed, or the backend's spec is refused (its `<name>`, never quoted, the user's name or home). Everything
  above holds except:
  - Launch: lib `bathys_sandbox::spawn_backend(&BackendSpec, &SpawnOptions) -> Result<SandboxChild, SpawnError>`
    (`BackendSpec`: the exec, the interpreter (bathys-proto `Paths::python`, §2), the bridge, the package,
    `<name>`, the plugin's `decky` dir, with `files.plugin` its `files/` dir (`/app/files`), the user's name and
    home, and the manifest's `programs`, `homeRead` and `systemRead`) returns once the isolation line shows bwrap,
    Landlock and seccomp; `run_backend_selftest` runs `--selftest escape --native` in a sandbox launched the same
    way. After the scope's `systemd-run` the command line is `bwrap --unshare-all --unshare-user --die-with-parent
    --new-session --clearenv --cap-drop ALL [--disable-userns] [--ro-bind <path> <dest> …] [--bind <path> <dest> …]
    --ro-bind-data <fd> /etc/passwd --ro-bind-data <fd> /etc/group --ro-bind-try /etc/localtime /etc/localtime
    --ro-bind-try /etc/ld.so.cache /etc/ld.so.cache --proc /proc --ro-bind /dev/null
    /proc/sys/kernel/random/boot_id --dev /dev [--size 134217728] --tmpfs /tmp [--ro-bind-fd <fd> <dest> …]
    --chdir / -- /app/bathys-sandbox --native [--programs] [--fsize <bytes>] --read <path> … --write <path> …
    --exec <path> … [--selftest escape --token-fd <fd>] -- <interpreter> -I -S -B -X utf8 /app/decky/bridge.py`:
    `--disable-userns` and `--size` where bwrap's `--help` lists them, no bind below an earlier read-only bind's
    destination, and the declared reads last, so a declared `/etc` or `/proc` file is the host's.
  - Descriptors: `--ro-bind-data` reads a memfd hostd wrote, `--ro-bind-fd` an `O_PATH` descriptor hostd opened;
    bwrap closes each once bound. They and the token pipe, whose number `--token-fd` gives, are the only
    descriptors above 2 a native launch passes on.
  - The exec's flags (only with `--native`, which runs only in a new user namespace): `--read`, `--write` and
    `--exec` are its Landlock rules (below), `--programs` allows process creation, `--fsize` sets `RLIMIT_FSIZE`
    (a backend's launch passes §5.5's quota left at start), and after `--` come the program and its arguments. A
    program that cannot be executed ends the exec with 72 and `BATHYS-ERROR load <message>`.
  - Binds: read-only the exec, the interpreter, its stdlib (`<prefix>/lib/python3.N` and the release's zip
    `<prefix>/lib/python3N.zip`, whichever exist, §5.5), the library closure of the
    interpreter, of its stdlib's extension modules and of each declared program, each declared program (`/usr/bin/…`
    at its path, `bin/…` in the package), `/app/decky` (the bridge), with `files.plugin` the plugin's `files/` dir at
    `/app/files` (where the bridge reads what `saveTo` saved, §5.5), the package at Decky's path, the declared
    `homeRead` files below `/home/<user>` and `systemRead` files at their paths, a made-up `/etc` (the `passwd` line
    `<user>:x:<uid>:<gid>::/home/<user>:/bin/sh`, with an empty GECOS field, the `group` line `<group>:x:<gid>:` of
    the user's group, named as in the host's `/etc/group`, else after the user, and the host's `localtime` and
    `ld.so.cache`) and `/dev/null` over `/proc/sys/kernel/random/boot_id`; read-write the plugin's three Decky dirs
    (§5.5, made `0700` when missing) and `/tmp` (a 128 MiB tmpfs, bwrap's `--size` where bwrap has it, charged to the
    scope); the user's own uid and gid (bwrap's default). An undeclared program is absent (`ENOENT`). hostd opens each
    `homeRead` and `systemRead` path as the broker does (`openat2` with `RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS`,
    plus `RESOLVE_BENEATH` `$HOME` for `homeRead`) and binds that descriptor (`--ro-bind-fd`) only if it is a regular
    file (for `systemRead`, one others may read); a directory, a missing path or any other file type is not bound.
  - Library closure: hostd never executes a file a package names. A package program's `PT_INTERP` is absent
    (static) or the pinned interpreter's loader, else the package is refused at pack, review and install, and
    hostd does not bind it. The interpreter's closure and its extension modules' come from its loader's `--list`
    (a module whose libraries are missing would not import, and adds none). A program's comes from that loader's
    `--list` run in a native sandbox whose only binds, besides `/etc/localtime` and `/etc/ld.so.cache`, are the
    exec and its libraries, the system library dirs (`/lib`, `/lib64`, `/usr/lib`, `/usr/lib64`) and the program
    or its package, and which reads neither `/dev` nor `/proc` (so a library path naming a pty or a pipe fails at
    once), without a scope (it is killed after 10 s); only paths below the system library dirs are bound (the
    package's own are in its bind), and a program whose listing fails is not bound. A listing, a failed one too,
    is kept per file, size and modification time.
  - Landlock (the exec's `--read`, `--write` and `--exec`): read the binds, `/dev` and of `/proc` only
    `/proc/self`; write the three dirs, `/tmp` and `/dev/null`; execute only the interpreter, `ld.so` and the
    declared programs; TCP bind and connect (ABI 4), abstract unix sockets and signals outside the domain (ABI 6)
    and truncation outside the writable dirs (ABI 3) denied. On an older ABI those rules are missing, and health
    names them (the backend's `IsolationReport.reason` starts with `Landlock ABI <n> lacks rules for …`, and
    health's `isolation.reason` ends with those words until the next backend starts).
  - seccomp: the wasm allowlist plus the syscalls CPython, its stdlib and declared programs were measured to need
    (`strace -f` over the corpus backends and the stdlib's file operations in the writable dirs; the list lives in
    bathys-sandbox with its measurement), including `execve` (Landlock decides what runs), `socketpair` only with
    `AF_UNIX` and `SOCK_STREAM` (flag bits allowed), `sendto` only with a null address, and `prlimit64`, `getpgid`,
    `getsid` and `setpgid` only with pid 0; never `sendmsg` or `recvmsg`. A measurement never adds a never-list call
    other than `execve` and `socketpair`. Process creation (a `clone` that makes no thread, `vfork`, `wait4`,
    `waitid`, `setsid`, and `kill`, `tkill` and `tgkill` within the sandbox) is allowed only when `programs` is not
    empty. Every other syscall, never-list included, fails with `EPERM` instead of killing the process (CPython and
    programs probe calls they can do without); `clone3` still fails with `ENOSYS`. `--selftest escape --native`
    counts `EPERM` as blocked and also tries a datagram `sendto` to a path and a `socketpair` of another type.
  - Without declared programs, the bridge adds a filter before any plugin code runs that answers `execve`,
    `execveat`, `fork`, `vfork` and non-thread `clone` with `ENOENT`, so a plugin probing for a program finds
    it not installed. Like the sandbox's filter, it answers `clone3` with `ENOSYS`, so threads start with `clone`;
    the bridge sets `no_new_privs` before adding it.
  - No `StoreLimits` and no CPU watchdog (backends loop by design): the scope bounds memory (`MemoryMax=512M`,
    `/tmp` included), CPU (`CPUQuota` and the other properties as for a plugin) and tasks (`TasksMax=64`).
  - `programs` limits which programs start, not native code: C extensions, `ctypes` and `ld.so` run code the
    package carries, inside the same sandbox, which is the boundary.

`bathys-sandbox` (bin) runs `/app/runtime.wasm` in wasmtime with WASI preview1: stdin/stdout/stderr inherited
(pipes to hostd), preopened dir `/plugin` read-only, no env, no args except `--plugin-dir /plugin`, no
sockets, no clocks beyond monotonic/realtime, linear memory capped (`StoreLimits`), stack/epoch limits: a
watchdog increments the epoch every 10 ms while wasm runs. A busy period starts when the module is handed the
end of a host line (or end of input). The store traps (runaway loop) once the period has used 2 s of CPU time
on the thread that runs wasm (its `pthread_getcpuclockid` clock), or has lasted 10 s of wall time whatever CPU
time it used (time blocked writing stdout/stderr does not count). Time the sandbox spends throttled by its
scope's `CPUQuota` or preempted does not count against the 2 s. If that clock cannot be read, the 2 s count
wall time instead (stricter). Optional `--cache <dir>` for precompiled modules (outside the sandbox only;
inside, no cache).

Exit status and stderr: 0 after `shutdown` or end of input; 64 usage, or a selftest without a valid token; 70 a
trap (stderr `BATHYS-TRAP <kind> <message>`); 71 isolation could not be applied (first line
`BATHYS-ISOLATION-FAILED <reason>`); 72 the module (native mode: the interpreter) could not be loaded; 73 another
sandbox failure (`BATHYS-ERROR <kind> <message>`); any other code is the runtime's (§5.2; native mode: the
interpreter's). Under bwrap, an exit code n of 129–192 is signal n −
128. `SIGSYS` is a seccomp kill or an `abort()` (hostd shows "SIGSYS (seccomp violation or abort)"), `SIGKILL`
     a kill or the scope's OOM killer.

### 5.2 Runtime protocol (stdio, newline-delimited JSON, UTF-8, one object per line, max 1 MiB per line)

Protocol violations: a line that is not exactly one JSON object; a line over 1 MiB; a lone surrogate; an
unknown `t`; a missing, mistyped or unknown envelope field (`t`, `id`, `ok`, `v`, `e` with its `code` and
`message`, `m`, `p`, `surface`, `inst`, `tree`, `ms`, `level`, `msg`, `data`); a `reply` with both or neither of `v`
and `e`; more than 1,000 active timers. hostd kills the sandbox and logs `protocol error`; it counts as a crash
(§4). Not violations: a `call` whose `p` is present but not an object, and every problem inside `p`, get an
`EINVAL` result; a `tree` for a surface instance or modal that is not open is dropped; a `reply` whose id is not
pending (it timed out, or was never sent) is dropped and counted (`plugins.list` `lateReplies`); a tree that
breaks §6 draws the error card (§6.3).
Inline payload rule: file contents, response bodies and other bytes carried inline in a param or a result are
at most 768 KiB in encoded form (after base64 or JSON escaping), in both directions, so every line fits; a read
that would exceed it fails with `EQUOTA` and returns nothing partial. The SDK checks it before sending (`EQUOTA`,
nothing sent).

Host → runtime:
```
{"t":"init","manifest":{...},"api":"1.2.0","locale":"pt-BR","steamLanguage":"brazilian","layers":{"l0":true,"l1":true,"l2":false,"l3":false},"settings":{...},"memoryLimitMb":64,"utcOffsetMin":-180}
{"t":"result","id":7,"ok":true,"v":<any>}                       reply to a runtime call
{"t":"result","id":7,"ok":false,"e":{"code":"EPERM","message":"..."}}
{"t":"invoke","id":3,"m":"<method>","p":{...}}                   host asks the plugin something; runtime answers with "reply"
{"t":"timer","id":12}                                            a timer the runtime set has fired
{"t":"shutdown"}
{"t":"part","id":7,"data":"..."}                                 (Phase D) a piece of a large backend.call result (§5.5)
{"t":"zone","utcOffsetMin":-300}                                 (Phase D) the device's time zone changed; utcOffsets as in init
```
Runtime → host:
```
{"t":"ready"}                                                    after main.js evaluated and plugin registered
{"t":"call","id":7,"m":"storage.get","p":{"key":"x"}}             broker call (§5.3)
{"t":"reply","id":3,"ok":true,"v":<any>} | {"t":"reply","id":3,"ok":false,"e":{"code":"EPLUGIN","message":"..."}}
{"t":"tree","surface":"panel","id":"main","inst":4,"tree":<UI tree>}   push a new tree for an open surface instance or modal (no inst for a modal)
{"t":"timer.set","id":12,"ms":250}  {"t":"timer.clear","id":12}
{"t":"log","level":"debug|info|warn|error","msg":"..."}
```
`locale` is a BCP 47 tag: Steam's client language mapped to BCP 47 when known, else from `LANG`, else `en`.
`steamLanguage` is Steam's own language name (`english`, `brazilian`, …), from Steam's `registry.vdf` (L0); it
is left out when unknown. `memoryLimitMb` (16–4096; hostd always sends it, absent means 64) is the sandbox's
linear-memory cap (§5.1); the runtime caps the QuickJS heap at it minus 8 MiB. `utcOffsetMin` (Phase D, §5.6;
−720 to 840, absent means UTC) is the device's current UTC offset in minutes, from the time zone hostd formats
`date` props in (§6.2). `utcOffsets` (Phase D; 1 to 32 `[from, min]` pairs, `from` in ms since the epoch and rising,
`min` in the same range) is the offset from each `from` on: the offset a year before the start, then every change of
the zone up to a year after it, so local times stay right across daylight saving time while the sandbox runs (a
run that lasts longer than a year keeps the last offset); hostd leaves it out when the zone has no change in that
time. `zone` (Phase D) carries the two again, as `init` would now: hostd looks the device's time zone up again every
minute (`TZ`, else `/etc/localtime`; not when its configuration fixes one) and, when it or its rules changed, sends
`zone` to every running runtime and shows `date` props (§6.2) in it from then on. The runtime passes both to the
plugin as `__bathys.utcOffsetMin` and `__bathys.utcOffsets`, `init`'s and then the latest `zone`'s. Buffers the
runtime builds outside the QuickJS heap (`atob`, `btoa`, `TextEncoder`, `TextDecoder`, `URL`, `URLSearchParams`, including
the URL parser's own) count against the sandbox's linear memory. When one cannot be allocated, the runtime
ends with its out-of-memory exit (5, `BATHYS-CRASH oom`), not a trap. Message ids are integers 0..2^53−1,
unique per direction while pending. A line nests at most 128 arrays and objects, envelope included; deeper is
a protocol violation either way. The runtime refuses to send one: a `call` rejects with `EINVAL` and nothing
is sent, a `reply` becomes an `EPLUGIN` error reply, and a `tree` is dropped with a log line (`pushTree`
throws a `RangeError` with `code` `EINVAL`, as for a line over 1 MiB). A host line deeper than 128 levels
settles the call it answers with `EINVAL`, is answered with `EINVAL` when it is an invoke, ends the runtime
when it is `init` (exit 3), and is otherwise logged and ignored. `JSON.parse` inside a plugin may still nest
1,000. `timer.set` `ms` is 0–2^31−1, with at most 1,000 active timers per plugin; a 1,001st throws a
`RangeError` with code `EQUOTA` and sends no `timer.set`. `log`: hostd keeps at most 50 lines per second per
plugin (`console.*` included), drops the rest and records one "n lines dropped" line once that second is over;
`msg` is cut to 4 KiB; each plugin's log file is capped at 1 MiB with one rotation (≤ 2 MiB per plugin).
`tree`: hostd forwards at most 10 trees/s per surface instance to Home, the overlay and web clients, and at
most 4/s to shim-l3; a newer tree replaces one still queued (latest wins), and dropped pushes are not errors.
Before `ready` (sent once `main.js` has evaluated, top-level `await` included) the runtime handles `result`,
`part`, `timer` and `zone` lines and keeps up to 64 invokes (4 MiB) in order, answering any more with `EINTERNAL`;
calls it makes meanwhile go out at once, so hostd answers calls from the first line on. `layers` is fixed for the run:
a layer is true when the plugin declares it, it is switched on and its health is ok or degraded at start.
`timer.set` arms a host-side one-shot timer (re-arms an armed id) that hostd answers with `timer`;
`setInterval` re-arms after each callback. The runtime exits 0 after `shutdown` or end of input, else 2 usage,
3 bad `init`, 4 `main.js` failed to load (missing, a syntax error, an `import`, or it threw while evaluating),
5 out of memory, 6 internal error; before a non-zero exit it writes a final `error` `log` line and the stderr
line `BATHYS-CRASH <kind> <message>` (`protocol`, `load`, `oom` or `internal`).

Error codes: `EPERM` (permission not granted / layer not declared), `EINVAL`, `ENOTSUP` (not available on this device),
`ERATE`, `EQUOTA`, `ENET`, `ETIMEDOUT`, `EINTERNAL`, `EPLUGIN` (plugin threw), `ENOENT` (not found), `EBUSY` (busy or refused for now).

Invoke methods (host → plugin): `activate {settings}`, `deactivate {}`, `render {surface, id, inst, ctx, format?}`
→ UI tree, `ui.event {surface, id, inst, handler, value}`, `surface.closed {surface, id, inst}`, `event {name,
payload}`, `command {id, ctx}`, `menu {id, ctx}`, `settings.changed {key, value, settings}`, (Phase D)
`backend.event {event, args}` (§5.5), `steam.callback {method, handle, args}` (§7.2), `layout {surface, id, inst,
view, boxes, layer}` (§6.8).
`surface` is one of `panel | gamePageSection | storePageSection | quickAccessTab | route | modal`; `render` is never sent for `modal`
(a modal's tree comes with `ui.modal.open` and later `tree` messages), and `surface.closed {surface:
"modal", id: <modalId>}` tells the plugin a modal closed. A `route` (Phase D, §7.3) instance's `id` is its
`contributes.routes` id.
Surface instances: hostd keeps one instance per (plugin, surface, id) for panels, quick access tabs and routes, and one
per (plugin, surface, id, ctx.appid) for game-page sections, and (Phase D) a separate one for each `format`. Each has
`inst`, an integer unique per sandbox run.
hostd sends `render` when the first renderer connection opens an instance, pushes each of its trees to every
connection that has it open, and sends `surface.closed` only after the last connection has closed it or gone
away. `inst` is carried in `render`, `ui.event`, `surface.closed`, `tree`, `ui.refresh` and `ui.modal.open`, and
in the §8.2 `surface.open` result, `surface.close`, `surface.tree`, `ui.event`, `ui.setting` and `link.open`.
For `surface: "modal"` it is left out: the modal id names the instance.
`format: "elements"` (Phase D) comes in the `render` of an instance shim-l3 opens for a plugin with the element look
(manifest `look`, §3.2) while its `elements` point is healthy (§7.3): the plugin may then answer, push and open modals
from it with element trees (§6.8) or §6 trees; without it, only §6 trees. The point is healthy once shim-l3 reported it
ok in the current injection, and the instance keeps its format while it is open: when the point stops being healthy,
hostd closes the plugin's element-tree instances as if shim-l3 had closed them (`surface.closed`, their modals too),
and shim-l3, which reported it, opens them again for §6 trees; one still opening then is closed once it has opened,
and its `surface.open` fails with `EBUSY`. The invoke `layout {surface, id, inst,
view, boxes, layer} -> {}` (Phase D, §6.8) brings shim-l3's report for such an instance, or its modal (`surface:
"modal"`, no `inst`): `view` `{w, h}`, the CSS size of the window its mount is in; `boxes` `{<key>: [x, y, w, h,
scrollLeft, scrollTop, scrollWidth, scrollHeight]}` in CSS px, `x` and `y` from the mount's top left, for the nodes with
`ref` and their element children whose box changed or that are first drawn with `ref` (at most 2,000 per report, each
`key` 1–64 bytes); `layer` the key
the host's layer shows, or `null`. hostd keeps the boxes of nodes the instance's newest tree delivered to that
connection holds and forwards at most 30 per second per instance, one at a time, merging those it holds back (`view`
and `layer` the latest's, `boxes` joined, the latest's alone once they would be more than 2,000, so a report stays
within a line); the reply is not used.
`ctx` is `{appid, name, isShortcut, installed}` for game-page sections and menus: Steam shows the page and menu of
every game in the library, and one never installed on this device has no manifest, so a Steam appid hostd does not
know there has `installed` false and Steam's own `name` for it (L2: `shim.internal` `app.name`, §7.1), `""` when Steam gives none within a second (a shortcut it does not know, or Home's, is `ENOENT`). For panels,
quick access tabs, routes and commands it is `{appid?}`: the game page on screen (the last `gamePage.opened` while
Steam's route is still that page), else the running game, else absent. Home's shortcut is never an app (§8.3): while
Home has focus, the running game is the one that ran before Home, if it still runs. A route's ctx is
`{appid?, params}` (Phase D): `params` maps each `:name` segment of its `path` to the value the last `ui.navigate` to
it gave (§5.6; `{}` until then). When the ctx of an open panel, quick access tab or route instance changes, hostd
sends `render` again with the new ctx (debounced 250 ms for `appid`) and pushes the result.
Replies: `render` replies with the tree; every other invoke replies `{}`. A handler that throws or rejects
is answered `e: {code, message}` with `code` the error's `code` when it is one of the codes above, else
`EPLUGIN`. `render` and `activate` time out after 5 s and `deactivate` after 2 s (a plugin that needs longer to
render replies with a skeleton and pushes the full tree later). `ui.event`, `surface.closed`, `command`, `menu`,
`event` and `settings.changed` time out after 30 s, and their clock is paused while a host dialog or modal of
the plugin is open. A timed-out invoke fails to its requester with `ETIMEDOUT` and is logged; it is not a crash.

Events (`event.name`): `app.started`, `app.stopped`, `gamePage.opened`, `session.resume`, `session.suspend`, `overlay.shown`,
`overlay.hidden`, `battery.changed`, `power.ac`, `steam.apps.running`, `hardware.changed` (payloads, permissions and sources in the table below).

| Event | Payload | Permission | Source |
|---|---|---|---|
| `app.started` | `{appid}` | steam.apps.read | L2 game-session notifications, else the L0 running-app scan (within 2 s) |
| `app.stopped` | `{appid}` | steam.apps.read | as app.started |
| `gamePage.opened` | `{appid}` | steam.apps.read | L2: the route of Steam's main window (`/library/app/<appid>`); needs L2 declared (§3.3) |
| `session.resume` | `{}` | none | logind PrepareForSleep(false) |
| `session.suspend` | `{}` | none | logind PrepareForSleep(true) |
| `overlay.shown` | `{}` | none | overlay window mapped |
| `overlay.hidden` | `{}` | none | overlay window unmapped |
| `battery.changed` | `{percent, charging, ac}` | system.info | power_supply, when the integer percent, charging or ac changes |
| `power.ac` | `{online}` | system.info | power_supply Mains/USB online |
| `steam.apps.running` | `{appids}` | steam.apps.read | sent when the name enters the effective set (and at sandbox start for manifest `events`), then on every change |
| `hardware.changed` | `{knob, reason}` | system.info | hostd: a lease ended, a rule applied, a read-back mismatched, a backend property changed, or the provider reported `reasserted-ac`, `reasserted-resume`, `overridden`, `capped-battery`, `raised-with-sustained` or a `reverted-*` reason |

`hardware.changed`: `knob` is a §11.2 knob id; `reason` is `lease-ended`, `rule`, `not-applied` (read-back
mismatch), `changed` (a backend property changed), `available`, `unavailable`, or the provider's
`reasserted-ac`, `reasserted-resume`, `overridden`, `capped-battery`, `raised-with-sustained`,
`reverted-temperature`, `reverted-sensor`, `reverted-sleep`, `reverted-disconnect` or `reverted-stop`
(§11.5; the provider's `set` and `released` arrive as `changed` and `lease-ended`). Home's shortcut never appears in
app events (§8.3). A plugin receives an event only while its permission is
granted and the name is in its manifest `events` or its runtime subscription. `events.subscribe` replaces the
runtime subscription set (the SDK always sends the full set; `[]` clears it); the effective set is manifest
`events` ∪ that set. The SDK leaves out names whose permission the manifest does not request (logging a
warning), so one missing permission does not block the rest. A stopped sandbox is started only for manifest
`events`. Shim events `steam.suspend` and `steam.resume` (§7.1) are host-internal and never reach plugins, nor does
`gamePage.closed`.

The runtime installs this bridge before evaluating `/plugin/<manifest.main>` (default `/plugin/main.js`) as an ES module:
```ts
globalThis.__bathys = {
  version: 1, api,
  manifest, layers, locale, steamLanguage?, utcOffsetMin, utcOffsets,  // from init; api is the host API version ("1.1.0"), steamLanguage only when init has it; the offsets init's, then the latest zone's (undefined when absent)
  call(method: string, params?: unknown): Promise<unknown>,       // rejects with Error{code,message}
  onInvoke(handler: (method: string, params: any) => unknown | Promise<unknown>): void,
  pushTree(surface: string, id: string, tree: unknown, inst?: number): void,  // surface may be "modal" with id = modalId (no inst)
  log(level: "debug"|"info"|"warn"|"error", ...args: unknown[]): void,
};
```
plus `console.*` (→ `log`), `setTimeout/clearTimeout/setInterval/clearInterval` (→ `timer.*`), `queueMicrotask`,
`TextEncoder/TextDecoder` (UTF-8), `atob/btoa`, `structuredClone` (JSON-compatible values), `URL` and
`URLSearchParams` (WHATWG). There is no `Intl`; plugins format dates and numbers through the `date` and `number`
props (§6.2), which hostd formats. No `eval`/`Function` constructor (the runtime disables them), no dynamic
`import()`, no module loader beyond main. The runtime caps QuickJS heap at the sandbox memory limit minus 8 MiB
and stack at 512 KiB. It is a single-threaded loop: run jobs → flush output → block reading the next stdin line.
It replaces lone surrogates with U+FFFD in every line it writes.

### 5.3 Broker methods (runtime `call`)

All params/results are JSON. Permission per §3.3. Methods that return nothing return `{}`.
```
plugin.info {} -> {id, version, dataDir:"(virtual)", layers:{l0, l1, l2, l3}}
plugin.asset.read {path, encoding?:"utf8"|"base64"} -> string
settings.get {} -> {<key>: value}
events.subscribe {names:[string]} -> {}
storage.get {key} -> value|null ; storage.set {key, value} -> {} ; storage.delete {key} -> {} ; storage.keys {} -> [string]
secrets.get {key} -> string|null ; secrets.set {key, value:string} -> {} ; secrets.delete {key} -> {}
fs.read {path, encoding?, offset?, length?} -> string ; fs.write {path, data, encoding?, append?:bool} -> {} ; fs.list {path?} -> [{name, dir, size}] ; fs.delete {path} -> {} ; fs.stat {path} -> {dir, size, modifiedMs}
fs.home.read {path, maxBytes?, encoding?} -> string ; fs.home.stat {path} -> {dir, size, modifiedMs}
fs.system.read {path, maxBytes?, encoding?} -> string ; fs.system.stat {path} -> {dir, size, modifiedMs}
toasts.show {title, body?, durationMs?} -> {}
net.fetch {url, method?, headers?, body?, bodyEncoding?:"utf8"|"base64", timeoutMs?, saveTo?} -> {status, headers, body, bodyEncoding, saved?}
steam.apps.list {installedOnly?:bool} -> [{appid, name, installed, sizeOnDisk?, lastPlayed?, playtimeMinutes?}]
steam.apps.library {after?:appid} -> {games:[{appid, name, installed, tags, reviewPct?, deck, vrOnly, shared, hidden, added?, lastPlayed?, playtimeMinutes?, cover?}], tagNames, next?}
steam.apps.details {appid} -> {appid, name, installed, isShortcut, installDir?, sizeOnDisk?, buildId?, lastUpdated?, compatTool?:{name, perGame}, shortcut?}
steam.apps.current {} -> {appid, name}|null
steam.apps.launch {appid} -> {}
steam.apps.launchOptions.get {appid} -> {text, managed:{vars, args}, warnings}
steam.apps.launchOptions.set {appid, vars?:{NAME: value|null}, args?:{add?, remove?}} -> {text}
steam.gamefiles.find {appid, root:"install"|"prefix", names:[glob], depth?, max?} -> {files:[{path, size}], truncated}
steam.gamefiles.stat {appid, root, path} -> {dir, size, modifiedMs}
steam.gamefiles.read {appid, root, path, offset?, maxBytes?, fromEnd?, encoding?} -> {data, encoding, offset, size}
steam.gamefiles.fileVersion {appid, root, path} -> {fileVersion, productVersion}|null
steam.user.current {} -> {steamid, persona}|null
steam.texts.get {keys} -> {texts}                          (L0: Steam's own UI texts; no permission)
steam.artwork.set {appid, kind:"grid"|"hero"|"logo"|"icon"|"wide", path} -> {} ; steam.artwork.reset {appid, kind} -> {}
steam.storage.usage {kind:"shaderCache"|"compatData"} -> {apps:[{appid, bytes}]}
steam.storage.clear {kind, appids:[appid]} -> {appids, bytes}
steam.movies.set {movie:"boot"|"suspend"|"throbber", path} -> {} ; steam.movies.reset {movie} -> {}
steam.home.suggest {appid, text} -> {} ; steam.home.clear {} -> {}
system.info {} -> {vendor, product, board, os:{id, name, version}, kernel, bootId, battery:{percent, charging, ac}|null, steamos:bool}
system.hardware.get {} -> {provider:{name, version, device, api, state}|null, knobs:[{knob, backend, available, owner, lease?, overridden, lastReadBack?, reason?}]}
system.hardware.release {knobs?:[string]} -> {}
system.sensors.read {gpuClocks?:bool} -> {cpuTempC?, gpu?, throttle?, fanRpm?, battery?, packageW?}
system.tdp.get {} -> {watts, min, max, effective?, capped?} ; system.tdp.set {watts} -> {}
system.gpu.get {} -> {level, levels:[string], clockMhz?, min?, max?} ; system.gpu.set {level, clockMhz?} -> {}
system.gpu.powerProfile.get {} -> {profile, available:[string]} ; system.gpu.powerProfile.set {profile} -> {}
system.gpu.range.get {} -> {minMhz, maxMhz, floorMhz, ceilMhz} ; system.gpu.range.set {minMhz, maxMhz} -> {}
system.profile.get {} -> {profile, available:[string]} ; system.profile.set {profile} -> {}
system.cpuBoost.get {} -> {enabled} ; system.cpuBoost.set {enabled} -> {}
system.cpuGovernor.get {} -> {governor, available:[string]} ; system.cpuGovernor.set {governor} -> {}
system.energy.get {} -> {profile, available:[string], held:bool, degraded?} ; system.energy.set {profile} -> {}
system.boost.get {} -> {mode, modes:[string], watts, offsetW, min, max, offsetMax, effective} ; system.boost.set {mode, watts?, offsetW?} -> {}
system.epp.get {} -> {byType:{<type>: string}, types:[string], available:[string]} ; system.epp.set {byType} -> {}
system.cpuLimits.get {} -> {maxPerfPct, minPerfPct, maxPerfPctMin, coreTypeMaxMhz:{<type>: int}, coreTypeRange:{<type>: [min, max]}} ; system.cpuLimits.set {maxPerfPct?, minPerfPct?, coreTypeMaxMhz?} -> {}
system.socBalance.get {} -> {balance, offset, balanceMin, balanceMax, offsetMax, active} ; system.socBalance.set {balance, offset} -> {}
system.power.conflicts {} -> [{id, name, kind:"blocks"|"cpu", unit?, active, how}]
system.chargeLimit.get {} -> {percent, min, max} ; system.chargeLimit.set {percent} -> {}
system.chargeBehaviour.get {} -> {value, available:[string]} ; system.chargeBehaviour.set {value} -> {}
system.fan.get {} -> {mode, modes:[string], reverted?} ; system.fan.set {mode} -> {}
system.profiles.get {} -> {rules, active:{rule:string|null, failed:[{knob, code, message}]}} ; system.profiles.set {rules} -> {} ; system.profiles.clear {} -> {}
system.bluetooth.get {} -> {available, powered, devices:[{address, name, icon, connected, battery?}]}
system.bluetooth.set {powered} -> {} ; system.bluetooth.connect {address, connected} -> {}
display.look.set {id} -> {} ; display.look.clear {} -> {}
session.env.read {source:"session"|"steam"} -> {NAME: value}
systemd.user.units {} -> [{unit, load, active, file}]
clipboard.write {text} -> {}
steam.call {method:"Namespace.Method", args?:[..]} -> any   (L2: plugin-callable allowlist, §7.2, + arity check; a registration -> {handle})
steam.store.get {store, path} -> any                         (L2: read-only, allowlisted store members)
steam.unregister {handle} -> {}                              (Phase D, §7.2: ends a registration)
ui.refresh {surface, id, inst} -> {}                         (host calls render again and pushes)
ui.confirm {title, body, lines?, ok, cancel?, destructive?} -> bool
ui.details {title, body, lines?} -> {}
ui.modal.open {surface, id, inst, tree} -> {modalId} ; ui.modal.close {modalId} -> {}
ui.openUrl {url} -> {opened}
ui.navigate {path?, back?, closeSideMenus?} -> {}            (Phase D, §5.6: exactly one; `back` and `closeSideMenus` true)
ui.styles {sheets:[string]} -> {}                            (Phase D, §6.9)
ui.ref {surface, id, inst?, key, op, args?} -> {}            (Phase D, §6.8 rule 11)
backend.call {method, args?} | {method, kwargs} -> any        (Phase D, §5.5)
actions.run {id} -> {code, stdout, stderr, truncated}         (Phase D, §12)
```
Steam reads come from Steam's on-disk files (L0), except the running app (L2 game-session notifications when the
shim is healthy) and launch options (L2 when healthy, §7.2 host-internal list). Results have the same shape either
way.

Rules that apply to every method:
- Checks run in this order and the first failure answers: (1) the broker's token bucket (§4; every call costs
  a token, valid or not) → `ERATE`; (2) unknown method → `EINVAL`, then permission not granted or base layer
  not declared → `EPERM`; (3) params not an object, unknown or mistyped fields → `EINVAL` (over a size limit
  `EQUOTA`); (4) for a method that needs a user activation: its own pre-checks (the `clipboard.write` lockout,
  the `ui.openUrl` open surface; a `ui.navigate` path that opens nothing is answered `{}` here), then a fresh
  activation must be present → `EPERM`; such a refusal counts
  towards no per-method limit; (5) the per-method rate and in-flight limits below → `ERATE`; a call the rate
  windows accept counts in them whatever happens after; (6) the activation is consumed; (7) the method runs
  (its backing interface or layer absent or unhealthy on this device → `ENOTSUP`). A call refused at step 4 or
  5 keeps its activation. `@bathysphere/fake-host` applies the same order.
- `appid`: integer 1..4294967295; an appid Steam does not know on this device → `ENOENT`.
- `encoding`: `utf8` (default) or `base64` (standard alphabet, padded). Decoding file bytes as `utf8` replaces
  invalid sequences with U+FFFD.
- `fs.*` and `plugin.asset.read` paths use the package-path syntax (§3.2), relative to the plugin's `files/`
  dir or the package root. Inline bytes in params and results obey the §5.2 inline payload rule.
- User activation: an accepted `ui.event` for this plugin from any handler except a slider or `textField`
  `onChange` and `onIndexChange`, or a `link.open` (§8.2); for `steam.apps.launch` and `ui.navigate`, also a
  `command.run` or `menu.run`. In an element tree (Phase D, §6.8 rule 6) only a `Click`, `ContextMenu` or `Submit` event and a
  component's press props (`onClick`, `onActivate`, `onOKButton`, `onSecondaryButton`, `onOptionsButton`,
  `onSelected`) are one; its other events (`Load`, `AnimationEnd`, `TimeUpdate`, …) never are. A method that needs one
  consumes it (step 6 above): one activation allows one such call; a
  `link.open`'s activation is spent on its own openUrl sheet. The window (2 s or 5 s below) does not count time
  while a host dialog of the plugin is open.
- Dismissal: the user dismisses a plugin's modal by a client's `surface.close` of the modal (also of one the plugin
  has just closed itself, by an id it was issued) or of its parent, or by their connection going while it shows the
  modal (hostd's own close of the parent, as shim-l3's points change, counts too); and a confirm or details sheet by
  anything but a confirm's OK: Cancel, B, closing the sheet, or its connection or the plugin's last surface going.
  Until the plugin's next user activation, `ui.modal.open`, `ui.confirm` and `ui.details` are then `EPERM`, so a
  plugin cannot open one again over the user's close; a modal the plugin closes itself, and a crash or stop of its
  run, dismiss nothing, and a press counts from when hostd takes it, so one taken before the dismissal does not lift
  it while the plugin's run is still starting.
- Per-method limits, per plugin, beyond the broker's 50/s (`ERATE`; "in flight" counts calls not yet answered):
  `steam.call` and `steam.store.get` together 10/s and 2 in flight; `net.fetch` 8 in flight; each `system.*.set`
  method 2/s, and 1 `system.*.set` call in flight; `system.chargeLimit.set` and `system.chargeBehaviour.set` 1
  per 10 s; `system.profiles.set` 1/s; `steam.gamefiles.find` 1/s and 1 in flight; `steam.apps.library` 30/min and 1 in flight; `system.sensors.read` 2/s;
  `steam.apps.launch` 1 per 30 s; `toasts.show` 1/s and 10/min; `ui.refresh` 4/s per surface instance;
  `ui.modal.open`, `ui.confirm` and `ui.details` 2/s each; (Phase D)
  `ui.styles` 2/s and `ui.ref` 20/s per surface instance. The
  `system.*.set` methods are `system.tdp.set`, `system.gpu.set`, `system.gpu.powerProfile.set`,
  `system.gpu.range.set`, `system.profile.set`, `system.cpuBoost.set`, `system.cpuGovernor.set`,
  `system.energy.set`, `system.boost.set`, `system.epp.set`, `system.cpuLimits.set`, `system.socBalance.set`,
  `system.chargeLimit.set`, `system.chargeBehaviour.set`, `system.fan.set` and `system.profiles.set`.

Per method:
- `plugin.info`: `layers` are booleans for the layers on for this plugin now (declared, enabled, healthy).
- `plugin.asset.read`: files under `assets/` and `i18n/`, plus `README.md`, `CHANGELOG.md`, `LICENSE`; anything
  else → `EPERM`; missing → `ENOENT`; files over 512 KiB → `EQUOTA`.
- `settings.get`: every manifest setting's current value (defaults filled in).
- `events.subscribe`: see §5.2. Unknown name → `EINVAL`; a name whose permission is not granted, or
  `gamePage.opened` without L2 declared → `EPERM`; on any error the set is unchanged.
- `storage.*`: keys 1–256 bytes, no control characters. One value ≤ 512 KiB as compact JSON (`EQUOTA`). Quota: the
  sum of key bytes and compact JSON value bytes ≤ 1 MiB; a `set` that would exceed it → `EQUOTA` and nothing is
  written. `get` of a missing key → `null`; `delete` of a missing key → `{}`; `keys` sorted by code point.
- `secrets.*`: same key rules; values ≤ 64 KiB; all values of a plugin ≤ 1 MiB (`EQUOTA`); `secrets.bin` is
  rewritten atomically on every `set` and `delete`; missing key → `null` / `{}`.
- `fs.read`: `offset` ≥ 0 (default 0); `length` ≥ 1 (default: to the end); offset at or past the end → `""`;
  missing → `ENOENT`; a directory → `EINVAL`.
- `fs.write`: atomic (temp file, fsync, rename), creates missing parent dirs, replaces an existing file;
  `append: true` appends to the file (creating it if missing) without the atomic rename. The 50 MiB quota covers
  all files including `saveTo` files, and `files/` holds at most 16,384 entries (`EQUOTA`, nothing written); a
  directory → `EINVAL`.
- `fs.list`: `[{name, dir, size}]` of one directory (default `files/` itself), sorted by `name`, `size` 0 for
  directories; missing → `ENOENT`. `fs.delete`: a file or an empty directory; missing → `ENOENT`; a non-empty
  directory → `EINVAL`. `fs.stat`: `{dir, size, modifiedMs}`; missing → `ENOENT`.
- `fs.home.read` / `fs.home.stat`: `path` must equal one manifest `homeRead` entry byte for byte (else `EPERM`).
  hostd opens it under `$HOME` with `openat2` `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS`;
  a symlink anywhere on the path → `EPERM`; missing → `ENOENT`. `read`: regular files only (else `EINVAL`), files
  over 512 KiB → `EQUOTA`; returns the first min(size, `maxBytes`) bytes (`maxBytes` 1..524,288, default the
  whole file). `stat` also works on a declared directory.
- `toasts.show`: `title` 1–64 chars, `body` ≤ 300 chars, `durationMs` 1,000–10,000 (default 4,000). Renderers
  draw every toast with the plugin's name and icon for `durationMs`, which hostd passes in the toast push; a
  renderer clamps a value outside 1,000–10,000 instead of dropping the toast.
- `net.fetch`: §5.4. `headers` in the result: lowercase names → string values, repeated headers joined with
  `", "`, `set-cookie` removed. `bodyEncoding`: `utf8` when the body is valid UTF-8, else `base64`. `saved`:
  `{path, size}` when `saveTo` was given (then `body` is `""`).
- `steam.apps.list`: sorted by `appid`; `sizeOnDisk` bytes, `lastPlayed` Unix seconds, `playtimeMinutes` integer;
  `installedOnly` (default false) keeps only installed apps. Non-Steam shortcuts appear (with `installed: true`)
  only when `steam.shortcuts.read` is granted. Home's shortcut never appears.
- `steam.apps.library`: the signed-in user's games as Steam's client holds them, owned or shared, installed or not,
  from L2 (`shim.internal` `library.read`, §7.2; `ENOTSUP` without it or before Steam has loaded the library):
  500 a page in `appid` order, after `after`; `next` is the `after` of the next page and absent on the last. Never
  non-Steam games or Home. `tags` Steam's store tag ids, strongest first, at most 32; `reviewPct` 0 to 100; `deck`
  Steam's Deck rating (0 unknown, 1 unsupported, 2 playable, 3 verified); `shared` a game lent through Steam Family;
  `hidden` in the user's hidden collection; `added` when the user got it, `lastPlayed`, Unix seconds; `cover` the
  portrait cover's `https` URL on Steam's image server; `tagNames` the names, in Steam's
  language, of the tags of the page's games, by tag id. hostd refuses a page from the shim that breaks any of these
  (`EINTERNAL`), also one whose names hold control, bidirectional or zero-width characters (the shim removes them), and
  a `next` but after a full page from its last game, so no answer makes a reader go round; `after` 4294967295 is an
  empty page. A user with no games gets `ENOTSUP`. `cover` is on `*.steamstatic.com` or `steamcdn-a.akamaihd.net`,
  printable ASCII, at most 512 bytes. Its consent words (§4.1) name hidden and Family games and when each was got,
  which those before consent-words revision 1 did not: a plugin whose last consent was asked with earlier words (no
  `consentWords`, §2) gets `EPERM` until an update or reinstall asks again. 30 a minute and 1 in flight.
- `steam.apps.details`: `isShortcut` (always; true for non-Steam shortcuts), `installDir` (the directory name,
  not a path), `buildId` integer, `lastUpdated` Unix seconds, `compatTool` `{name, perGame}` (the effective
  compatibility tool's internal name, from Steam's per-app mapping with `perGame: true` or from the default
  mapping `"0"` with `perGame: false`; absent when neither applies), `shortcut` `{exe, startDir, launchOptions}`
  (strings; only for shortcuts and only with `steam.shortcuts.read`). For a game not installed here, with L2 and
  Steam's name for it, only `appid`, `name`, `installed: false` and `isShortcut: false`; else `ENOENT`.
- `steam.apps.current`: the game Steam reports as running (L2 game-session notifications when healthy, else the
  L0 running-app scan), else gamescope's focused Steam app, else `null`; never Home's shortcut (§8.3).
- `steam.apps.launch`: hands `steam://rungameid/<appid>` to Steam and returns `{}`. It needs a user activation
  within the last 5 s (else `EPERM`).
- `steam.apps.launchOptions.get`, `steam.apps.launchOptions.set` and `steam.apps.launch` on an app with
  `isShortcut: true` → `EPERM`.
- `steam.apps.launchOptions.get`: `text` is the app's whole launch-options string; `managed` holds the declared
  vars present (`{NAME: value}`) and declared args present (`[string]`); `warnings` ⊆ `"unparsed"` (see Parsing;
  `set` is refused with `EINVAL` until the user fixes it), `"wrapper"` (a non-assignment word before
  `%command%`), `"tail"` (a control operator after `%command%`; the tail is kept verbatim), `"fromFile"` (read
  from `localconfig.vdf` while Steam runs; may be stale).
  Parsing: if the text contains `%command%`, it is split into POSIX shell words, keeping quotes as written.
  Exactly one word must equal `%command%` and no other word may contain it; otherwise, or with unbalanced
  quotes, the warning is `"unparsed"`. Before it, `NAME=value` words are vars and other words are wrapper words.
  Args are the words after it up to the first unquoted control operator (`;` `&` `|` `&&` `||` `(` `)` `<` `>`
  `>>` `2>` or a newline); that operator and everything after it form the tail. If the text has no `%command%`,
  it is split the way Steam splits game arguments: whitespace separates words, `'` and `"` group and are
  removed, and `\` is literal; every word is an arg.
- `steam.apps.launchOptions.set`: L2 healthy required (`ENOTSUP`); the app running → `EBUSY`; an undeclared
  var or arg → `EPERM`; a value failing its `values` regexes or the §3.2 character set → `EINVAL`. `vars` maps
  each name to a new value or `null` (remove); `args.add` appends declared args not yet present, before the tail;
  `args.remove` removes them. Every word the plugin does not manage keeps its text and order. A var already
  present is replaced in place; if a managed var appears more than once, the last copy is replaced in place and
  earlier copies are removed; a new var goes at the start. If the result has vars or wrapper words and the text
  had no `%command%`, `%command%` is inserted after them and before the args, and each existing arg is re-quoted
  as one single-quoted shell word (`'` written as `'\''`) unless it matches `^[A-Za-z0-9_./=:,+@%^-]+$`. Words are
  joined with one space; a result over 4,096 bytes → `EINVAL`. hostd writes through the shim (§7.2), reads the
  options back within 2 s and returns `{text}`; a read-back mismatch → `EINTERNAL`. L0 files are never written.
  `schemas/fixtures/launch-options/` holds input, operation and expected-text cases (OXP3Deck's `launchopts`
  cases included); hostd's parser is tested against them.
- `steam.gamefiles.*`: `root` `"install"` = `steamapps/common/<installDir>` in the app's library, `"prefix"` =
  `steamapps/compatdata/<appid>/pfx` in the same library (for shortcuts: in the primary library; `"install"`
  → `ENOTSUP`); a missing root → `ENOENT`. `path`: relative, `/`-separated, segments of any UTF-8 except `/`,
  NUL and control characters, no `.` or `..` segments, ≤ 1,024 bytes; opened with `openat2`
  `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS` (a symlink → `EPERM`). Under `root: "prefix"`,
  paths at or below `drive_c/users/` and the files `user.reg`, `userdef.reg` and `system.reg` at the prefix root
  (all compared ASCII case-insensitively) → `EPERM`; `find` never descends into `drive_c/users/` and never lists
  those files. `find`: `names` 1–16 globs of 1–64 bytes with `*` and `?` only, matched ASCII case-insensitively
  against base names of regular files; `depth` 1–10 (default 10) levels below the root; `max` 1–20,000 (default
  20,000) directory entries visited; symlinks are neither followed nor listed; `files` sorted by `path`;
  `truncated` is true when `max` or a 5 s time limit stopped the walk. `stat`: `{dir, size, modifiedMs}`. `read`:
  regular files only (else `EINVAL`), `maxBytes` 1–262,144 (default 262,144), `offset` default 0, `fromEnd: true`
  reads the last min(size, `maxBytes`) bytes and ignores `offset`; result `{data, encoding, offset, size}` with
  `offset` the actual start and `size` the file size. `fileVersion`: the PE `VS_FIXEDFILEINFO` as `"a.b.c.d"`
  strings; not a PE file or no version resource → `null`; the host parser reads at most the first 16 MiB.
- `steam.user.current`: `steamid` is the SteamID64 as a decimal string; `null` when nobody is logged in.
- `steam.texts.get`: 1–64 `keys` of 1–128 ASCII letters, digits, `_`, `-` and `.` (`EINVAL` else); `texts` holds
  those of Steam's `steamui/localization/shared_<language>-json.js` and `steamui_<language>-json.js` (the second
  winning) in its language (`init.steamLanguage`), else English, and leaves out the rest; hostd reads the files
  again only when they change. They are Steam's own interface texts, so no permission guards them.
- `steam.artwork.set`: `appid` a game installed here, a non-Steam one, or with L2 and `steam.apps.read` any Steam knows
  (else `ENOENT`). `reset` takes any. With L2 Steam shows the change where it next draws the game (an `icon` from its
  next start, as every change without L2). A plugin's artwork may take 2 GiB (else `EQUOTA`). `path` is `asset:<package path>` or a path under the plugin's `files/` (needs
  `files.plugin`, else `EPERM`); the file is a png or jpg of ≤ 10 MiB (`EQUOTA`). The media worker decodes and
  re-encodes it to PNG (≤ 4096×4096, metadata stripped) before writing. hostd writes with `openat2`
  `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS` to a temp file in the current user's grid folder and renames it into
  place. Before the plugin's first `set` for an (appid, kind), hostd copies what was there to
  `data/plugin-data/<id>/artwork-backup/`; `reset` restores it, or removes the file when there was none.
- `steam.storage.usage`: the apps with a folder in `steamapps/shadercache` or `steamapps/compatdata` of any Steam library
  (folder names that are app ids; Home's shortcut never), with the bytes of their regular files, most first; the walk
  follows no links and stops at 1,000,000 entries (`EQUOTA`). 2 calls per second (one per kind), 1 `steam.storage.*` in flight.
- `steam.storage.clear`: needs a user activation within 5 s; refuses a running game's app id and one without a folder
  (`EBUSY`, `ENOENT`, before asking). hostd then shows its own confirm (§5.3 dialogs, the 1 s input delay) in the
  renderer the plugin was used in: "Delete shader cache?" or "Delete game data?", the plugin's name, the games with
  their sizes, and for compatibility data "Games may keep saves and settings here that are not in Steam Cloud."
  Cancelled → `{appids: [], bytes: 0}`. It removes each folder without following links (a link is removed, not followed).
- `steam.movies.set`: `path` is `asset:<package path>`, a path under `files/` (needs `files.plugin`) or under
  `decky/runtime/` (the Decky backend's runtime dir); a webm (EBML header) of ≤ 50 MiB (`EQUOTA`, `EINVAL`). hostd copies
  it to Steam's `config/uioverrides/movies/<file>` (`deck_startup.webm`, `steam_os_suspend.webm`,
  `steam_os_suspend_from_throbber.webm`) as `steam.artwork.set` writes, saving the user's own file first to
  `data/plugin-data/<id>/movies-backup/`; a later `set` while Steam's file is no longer the plugin's is `EBUSY`. `reset`
  removes the plugin's file and restores the saved one; while Steam's file is someone else's it changes nothing and keeps
  the saved one. Steam plays it
  as it is: it is not re-encoded.
- `system.info`: `vendor`, `product`, `board` are DMI strings (`""` when unreadable; serials are never read);
  `os` from os-release (`id` = ID, `name` = NAME, `version` = VERSION_ID or BUILD_ID, `""` if neither);
  `kernel` is the release string; `bootId` the first 32 hex of HMAC-SHA256(key = the boot UUID, message = the
  plugin id), so it changes every boot and differs between plugins; `battery` `null` when there is none, else
  `percent` integer 0–100, `charging` (status Charging), `ac` (true when a `Mains` or `USB*` power_supply
  entry whose `scope` is not `Device` reports `online` 1; with no such entry, when the system battery's
  `status` is not `Discharging`; with neither an adapter entry nor a battery, the device is on mains);
  `steamos` is true when os-release ID is `steamos`.
- `system.sensors.read`: `cpuTempC` number (CPU package); `gpu` `{busyPct?, curMhz?, actMhz?, reasons?:
  [string]}`; `throttle` `{cpuMs?}` (cumulative package throttle time, the sum of
  `thermal_throttle/package_throttle_total_time_ms` over CPUs); `fanRpm` integer; `battery` `{drawW?,
  timeLeftMin?, timeToFullMin?}`. A field the device does not expose is left out. hostd reads only files whose
  mode grants others read, under `/sys/class/hwmon`, `/sys/class/power_supply`, `/sys/class/drm/card*/device` and
  `/sys/devices/system/cpu/cpu*/thermal_throttle`, and never reads an energy counter (`energy_uj`) itself.
  `packageW` (Phase H) is the CPU package power in W from the Hw1 provider's `PackagePower1.Sample` (§11.5),
  rounded to 0.1 W over a window of at least 1 s; it is present only with a provider and permission
  `system.power.advanced`. `gpu.busyPct`: amdgpu
  `gpu_busy_percent` when present; on xe, 100 − (idle-residency delta ÷ wall-clock delta × 100) since this
  plugin's previous call, left out on the first call and when the previous call is more than 10 s old.
  `battery.drawW`: `power_now`, or `current_now × voltage_now`, in W, positive while discharging. `timeLeftMin`:
  `energy_now / power_now` (or `charge_now / current_now`) × 60 while discharging. `timeToFullMin`:
  `(energy_full − energy_now) / power_now` (or the `charge_*` equivalent) × 60 while charging. `curMhz` and
  `actMhz` are read only when `gpuClocks` is true and a surface of the plugin is open (§7.3 for L3 tabs).
- Hardware methods (Phase H; the `get` and `set` methods of the §11.2 knobs, from `system.tdp.*` to
  `system.fan.*`, without `system.power.conflicts`): served by the knob's backend (§11.2); an absent backend →
  `ENOTSUP` with the reason; a value outside the backend's range, hostd's device table or set → `EINVAL`,
  nothing written, never clamped; another plugin's lease → `EBUSY` naming it; every set needs an open surface of
  the plugin (`EPERM`). hostd reads every write back within 1 s; a mismatch →
  `EBUSY` naming the owner when known (Steam, another daemon, a relayed remote). Level, profile, governor and
  mode names are the backend's. A set that needs a hardware confirm (§4) shows it in Home or the overlay and
  continues when the user accepts it; declined → `EPERM`; no Home or overlay surface of the plugin open →
  `EBUSY`.
- `system.tdp.get`: `effective` and `capped: "battery"` appear when a provider holds a value above its battery
  maximum (§11.4). `system.chargeLimit.set {percent: 100}` means no limit; hostd sends steamos-manager's `-1`
  only when `Manager2.DeviceModel` is a Steam Deck. `system.chargeLimit.get` reports a level of 0 as 0, except on
  a Steam Deck, where 0 means no limit and is reported as 100; a level steamos-manager reports as −1 (unknown) →
  `ENOTSUP`.
- `system.energy.*`: power-profiles-daemon or tuned-ppd. `power-saver` and `performance` take a hold with the
  plugin id as application id; `balanced` releases it; `available` is the daemon's list; `held` is true while
  the plugin holds one; `degraded` is the daemon's `PerformanceDegraded` reason when not empty; absent or not
  authorized for hostd → `ENOTSUP` with a health reason. hostd never sets `ActiveProfile` for a plugin.
- `system.boost.set`: `mode` from `modes`; `watts` only with `manual`, in `[min, max]`; `offsetW` only with
  `follow`, in `[0, offsetMax]`; `effective` is the PL2 the provider holds now.
- `system.epp.set`: keys from `types`, values from `available`; `ENOTSUP` while power-profiles-daemon or tuned
  runs.
- `system.cpuLimits.set`: at least one field; `maxPerfPct` in `[maxPerfPctMin, 100]`; `minPerfPct` only while on
  AC (else `EBUSY`) and at most min(50, `maxPerfPct`); `coreTypeMaxMhz` keys from the provider's core types,
  values in `coreTypeRange`.
- `system.socBalance.set`: values in `[balanceMin, balanceMax]` and `[0, offsetMax]`; `active` is false while the
  platform profile is not `balanced` (the value is held and applied when it is).
- `system.gpu.range.set`: `floorMhz ≤ minMhz ≤ maxMhz ≤ ceilMhz`; the range is used while the GPU level is
  `auto`.
- `system.chargeBehaviour.set`: `auto` or `inhibit-charge-awake` only. `system.fan.set`: modes from `modes`
  (`auto`, `quiet`, `max`, or steamos-manager's `os` and `firmware`). `system.fan.get` `mode` may also be
  `manual`, a Hw1 provider's read-back of a duty that is neither its quiet nor its full duty (another writer's, a
  stopped fan included); `manual` is never in `modes`, `system.fan.set {mode: "manual"}` is `EINVAL`, and the
  host's Take control never writes it. `reverted` is `temperature`, `sensor`, `sleep`, `disconnect` or `stop`
  after a provider revert.
- `system.bluetooth.*` (BlueZ, §11.2): `get` lists the paired devices of every adapter (`available` false when BlueZ
  does not run or has no adapter); `powered` is the state of the adapter that holds a paired device, else of the lowest
  path. `name` is the device's alias, `icon` BlueZ's icon name (`""` when it has none), `battery` BlueZ's `Battery1`
  percentage, else the `capacity` of the kernel power supply whose name holds the address (a DualSense's
  `ps-controller-battery-<address>`), absent when neither. `set` turns that adapter on or off. `connect` connects or
  disconnects a paired device (`address` `AA:BB:CC:DD:EE:FF` in either case, else `EINVAL`; not paired → `EINVAL`;
  already in that state → `{}`; the adapter off → `EBUSY` "Bluetooth is off", BlueZ's other refusals `EBUSY` with its
  message, no answer within 30 s → `ETIMEDOUT`); a device on another adapter connects only while that adapter is on.
  `set` and `connect` need an open surface of the plugin and are `EPERM` in safe mode. BlueZ not running, no adapter or
  BlueZ refusing hostd → `ENOTSUP` (`get`: `available` false); BlueZ's list not within 5 s → `ETIMEDOUT`. `get` 4 calls
  per second and 1 in flight, `set` and `connect` 2 per second and 1 in flight together.
- `steam.home.*`: `suggest` makes `appid` the home suggestion, with `text` (1 to 80 characters, not only spaces, no
  control, format, line or paragraph separator characters, else `EINVAL`) as its line, replacing any other plugin's:
  a game installed here or, for a plugin that also holds `steam.apps.read`, one Steam names (L2), never a non-Steam
  game or Home (else `ENOENT`), so without `steam.apps.read` the answer says nothing of the rest of the library.
  `clear` removes the plugin's own suggestion and changes nothing else. The suggestion is the `homeSuggestion` mount
  of `l3.mounts` (§7.1: `id` the appid, `title` the line) while the plugin is enabled, runnable and granted
  `steam.home` and the point is not paused, so it shows only while L3 runs; it is the host's until hostd restarts.
  Both together 10 a minute.
- `system.profiles.set`: `rules` has 0–64 entries `{id, when:{app?, power?, batteryBelow?}, set}`; `id`
  `^[a-z0-9][a-z0-9-]{0,47}$`, unique; `app` an appid; `power` `"ac"` or `"battery"`; `batteryBelow` 5..50; no
  two rules share a `when`; a rule whose `set.cpuLimits` has `minPerfPct` must have `when.power` `"ac"` (else
  `EINVAL`, whatever the power source is now); `set` has at least one of `boost`, `energy`, `epp`,
  `cpuLimits`, `socBalance`, `gpuRange`, `fan`, `chargeBehaviour` (`boost`, `cpuLimits`, `socBalance` and
  `gpuRange` shaped as the params of their set methods, `epp` as the `byType` map, `energy`, `fan` and
  `chargeBehaviour` as the bare value string), each needing its knob's permission (`EPERM`). Values are
  validated (`EINVAL`) and leases taken (`EBUSY`) at set time; confirms needed by a rule's values are asked
  then. Rules are applied by §11.8; refusals at apply time are listed in `active.failed`, never clamped. `get`
  returns the stored `rules` and `active.rule`, the id of the rule that won last. `clear` removes the rules
  and releases every knob they held. At most 64 KiB as compact JSON (`EQUOTA`).
- `system.hardware.get`: `knob` ∈ `tdp`, `gpu`, `gpuPowerProfile`, `profile`, `cpuBoost`, `chargeLimit`,
  `governor`, `energy`, `boost`, `epp`, `cpuLimits`, `socBalance`, `gpuRange`, `fan`, `chargeBehaviour`,
  `packagePower`; `backend` ∈ `steamos-manager`, `steamos-manager-remote:<bus name>`, `ppd`, `tuned-ppd`,
  `provider`, `none`; `owner` ∈ `steam`, `self`, `other`, `none`; `lease` the holder's plugin name (only for
  leased knobs with a holder); `lastReadBack` `"ok"` or `"mismatch"`; `reason` why the knob is unavailable;
  provider `state` ∈ `ok`, `unrecognised`, `revoked`, `disabled`, `grants-missing`. `system.hardware.release`:
  `knobs` (default: all) are leased knob ids (else `EINVAL`); knobs the plugin does not hold are skipped.
- `fs.system.read` / `fs.system.stat`: `path` must equal one manifest `systemRead` entry byte for byte (else
  `EPERM`); opened with `openat2` `RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS` (a symlink → `EPERM`); only
  files whose mode grants others read (else `EPERM`); regular files ≤ 512 KiB (`EQUOTA`; `stat` also works on
  a declared directory); missing → `ENOENT`; `maxBytes` and `encoding` as `fs.home.read`.
- `system.power.conflicts`: one entry per other power manager found as the user, from a fixed, reviewed table
  in hostd: installed unit files (never asking the systemd system manager), processes (`/proc/*/comm`), bus
  owners, Decky
  plugins (their `plugin.json` names and Decky's disabled list) and TdpLimit1 remotes registered with
  steamos-manager except those the table marks cooperative. `id` is the table id; v1.1 ids: `thermald`,
  `power-profiles-daemon`, `tuned`, `tuned-ppd`, `intel_lpmd`, `powerstation`, `oxp3-tdp-sync`, `onex3-tdp`,
  `hhd`, `decky-simpledeckytdp`, `decky-powercontrol`, `decky-powertools`, and `som-remote:<bus name>` for a
  TdpLimit1 remote. The table marks the Hw1 provider's remotes (`io.github.featherwolf.Bathysphere.Hw1.*`,
  §11.6) cooperative; other remotes, such as `som-remote:local.oxp3.Tdp` of the `oxp3-support` package, block.
  `name` is a display name, `kind` `"blocks"` (would fight power limits) or `"cpu"` (changes
  CPU energy policy), `unit` the systemd unit if any, `active` whether it runs now, `how` plain-words guidance
  from the table (≤ 300 chars).
- `display.look.set`: `id` is one of the plugin's own `looks`. hostd parses the `.cube` (`LUT_3D_SIZE` 2–65,
  finite values clamped to [0, 1], ≤ 65³ data lines, nothing else; else `EINVAL`) and passes gamescope only a
  re-serialised copy in `$XDG_RUNTIME_DIR/bathysphere/looks/`. The active look is suspended while Home or the
  overlay has focus or a consent prompt or host dialog is shown, and restored afterwards; it is cleared at every
  hostd start and when the plugin is disabled.
- `session.env.read`: `"session"` = the systemd user manager's environment; `"steam"` = the environment of the
  running Steam client process (`ENOENT` when Steam is not running). Returns only declared names that are set;
  values over 4 KiB are left out.
- `systemd.user.units`: one entry per declared unit in manifest order: `load` (LoadState), `active`
  (ActiveState), `file` (UnitFileState, `""` when none), as systemd reports them over the session bus.
- `clipboard.write`: text ≤ 64 KiB into the session clipboard. Allowed only within 2 s of a user activation of
  this plugin, one write per activation (else `EPERM`). It is refused (`EPERM`) for 60 s after a host Copy
  button (instructions card or `code`) was used, which renderers report with `copy.done {plugin}` (§8.2; the
  shim op of the same name on L3, §7.1).
- `steam.call`: `method` must be on the plugin-callable allowlist and the plugin must hold the entry's
  `permission` (else `EPERM`), and it must be in the contract of the running build (else `ENOTSUP`); `args` ≤ 16
  JSON values (default `[]`), count checked against the contract arity (`EINVAL`); 5 s timeout (`ETIMEDOUT`);
  Steam threw → `EINTERNAL`. The result is serialised in Steam by the rules of `steam.store.get` below
  (`undefined` → `null`). Phase D, in this order: a write or a registration needs a consent asked by a host of API
  1.2.0 or later, and a write the manifest's `steamWrites` (else `EPERM`); then the checks above, where a
  registration's arguments are those before its callback (the shim adds the callback, which counts toward the
  arity), and each argument of a write or registration must keep to its entry's rule (else `EINVAL`); last, a
  write needs an open surface of the plugin or a user activation of it in the last 2 s (§5.3 above: a `ui.event`;
  a command or menu run does not count), which it does not consume, unless its `steamWrites` entry has
  `background: true` (else `EPERM`). A write returns Steam's result; a registration returns `{handle}` and its
  callbacks come as `steam.callback` invokes (§7.2).
- `steam.unregister` (Phase D): ends the plugin's registration `handle`; a handle it does not hold is no error
  (`{}`).
- `steam.store.get`: `store` one of the §7 stores that has entries in the allowlist; `path` a string
  `^[A-Za-z_$][A-Za-z0-9_$]*(\.[A-Za-z_$][A-Za-z0-9_$]*){0,7}$`. `path` must equal an allowlisted member path or
  extend it (else `EPERM`), and the plugin must hold that entry's `permission`. Every segment, and every key met
  while serialising, is matched against the §7.2 never-list names: a matching segment → `EPERM`, a matching key
  is left out. Segments `__proto__`, `prototype` and `constructor` → `EINVAL`. The shim reads own properties
  only, never the prototype chain. Accessors run only on objects that MobX reports as observable; other accessor
  properties read as `null`. Function values read as `null`. The result is JSON with depth ≤ 8, cycles as
  `null`, ≤ 256 KiB.
- Serialising in Steam (`steam.call` and `steam.store.get`): the shim never calls `JSON.stringify` on Steam
  objects. It serialises incrementally in slices of at most 20 ms, yielding to Steam's event loop between
  slices, and fails with `EQUOTA` once it has written 256 KiB or visited 20,000 values.
- `ui.refresh`: the surface instance must be open (else `EINVAL`).
- Host dialogs: a plugin has at most one modal and at most one dialog open at a time. Dialogs are `ui.confirm`,
  `ui.details`, the `details` dialog (§6.2), the `ui.openUrl` sheet and the rich-text link picker (§6.4). A dialog
  may open over that plugin's modal; it then appears on the modal's renderer. A second modal or a second dialog →
  `EBUSY`. They need an open surface of the plugin and appear on the renderer connection that most recently sent a
  `ui.event`, command or `surface.open` for that plugin and still shows one of its surfaces (else `EINVAL`); a modal
  stays on the connection it opened on. The host draws them with the plugin's name and icon; they never cover a
  consent prompt. A dialog is answered only over the connection that received its `dialog.open` push; `dialogId` is
  128 random bits written as 32 lowercase hex; an answer from any other connection → `EPERM`. Limits: `title` 1–80
  chars, `body` 1 B–4 KiB, `lines` ≤ 32 strings of ≤ 200 chars, `ok` and `cancel` 1–32 chars (`cancel` defaults to
  the host's "Cancel"). Their `body` and `lines` are readable stops of at most 600 characters, cut as richText's are
  (§6.4) and at line breaks first, and an `openUrl` sheet's address and QR code are readable stops too, so the D-pad
  reaches all of a tall one.
- `ui.confirm`: resolves `true` for OK and `false` for Cancel, B, or the surface closing. `destructive: true`
  draws OK as danger and puts the initial focus on Cancel. After a dismissal (above), `EPERM`.
- `ui.details`: resolves `{}` when the user closes it. After a dismissal (above), `EPERM`.
- `ui.modal.open`: `surface`/`id`/`inst` name an open surface instance of this plugin (not a modal); `tree` follows §6
  (root `panel`), or §6.8 when the parent is an `elements` instance (§5.2; the modal then opens on the shim-l3
  connection that shows it, else `EINVAL`); returns `{modalId}` (`m:<n>`, n decimal). The plugin updates it with
  `tree` messages for `("modal", modalId)` and receives its `ui.event`s with that surface and id. B, or closing the
  parent surface, closes it and sends `surface.closed {surface: "modal", id}`; on an element-tree modal B and a tap
  outside it close it at once, whatever its props say (§6.8 rule 9). After a dismissal (above), `EPERM`. While a host
  dialog of the plugin (`ui.confirm`, `ui.details`, the `openUrl` sheet) is open, no modal opens over it: `EBUSY`.
  (Phase D) Over the plugin's share of shim-l3's queue (§7.1) no modal opens: `EBUSY`. `ui.modal.close`: closes it; an id that
  was never issued → `EINVAL`; an already closed one → `{}`.
- `ui.styles`: replaces the plugin's document stylesheets (§6.9) with at most 64 `sheets` of at most 256 KiB each, within
  §6.9's limits (else `EQUOTA`, and the set stays as it was), at most 2 calls per second (`ERATE`); only a plugin with
  the element look (manifest `look`, §3.2) may call it (else `EPERM`). hostd checks them, skipping a sheet whose text it
  has checked already in the set, and pushes the result to shim-l3, and to a store page that draws a section of the
  plugin (§7.4), when it changed (§6.9 rule 5). The set belongs to
  the sandbox run that set it: it is empty again when the run ends, and a call of a run that ended, still waiting for
  its check or not, is `EPERM` and sets nothing.
- `ui.ref`: an action on a node of an element tree (§6.8 rule 11). `surface`/`id`/`inst` name an open `elements`
  instance of this plugin or one of its modals (`surface: "modal"`, no `inst`), and `key` a node with `ref: true` in
  its newest delivered tree (else `EINVAL`); `op` is `focus`, `blur`, `scrollIntoView`, `scrollTo`, `scrollBy`, `play`, `pause`,
  `showPopover`, `hidePopover`, `requestFullscreen` or `exitFullscreen`; `args` only `{block?, inline?, behavior?}`
  for `scrollIntoView`, `{left?, top?, behavior?}` for `scrollTo` and `scrollBy` (`block` and `inline` `start`,
  `center`, `end` or `nearest`, `behavior` `auto`, `instant` or `smooth`, `left` and `top` numbers). `showPopover` and
  `requestFullscreen` need a user activation of the plugin within 2 s, which they consume; `scrollIntoView` and
  `play` of a `video` the newest delivered tree has without `muted` need one, which they do not consume (else
  `EPERM`); these are checked when the call runs, after its rate limit, as `closeSideMenus`'s. `focus` needs one
  too, which it does not consume, except one `focus` per move of Steam's focus that the user made (with the gamepad
  or the keyboard, never a DOM focus event, so such a `focus` cannot lead to another), while that focus is inside the
  instance's mount: without an activation hostd pushes it marked `noActivation: true`, and shim-l3 checks both and
  drops it otherwise, so a plugin can hand focus on but not hold it. shim-l3 counts a focus as the user's move when a
  gamepad button or a key came within a second before it, with no pointer press since and no commit of any of the
  plugin's trees in that document between them (another plugin's commit ends no move); a focus shim-l3 makes for
  `ui.ref` never counts. While a host dialog of the instance is open (§8.2), shim-l3 drops
  every `focus` and scroll, so Steam's focus stays in the dialog. At most 20 per second per
  instance (`ERATE`). hostd pushes it as `ref` to the shim-l3 connection that shows the instance; while that
  connection holds as many of the plugin's pushes as §7.1 lets it, `EBUSY` (Steam is busy).
- `ui.openUrl`: `url` is `https://`, ≤ 2,048 bytes, no userinfo, no port other than 443, host a valid hostname
  (§3.2 rules, no IP literals); any other scheme → `EINVAL`. Every call needs a fresh user activation within
  2 s (else `EPERM`) and an open surface (else `EINVAL`). hostd then shows the `openUrl` sheet, a host dialog:
  the full URL with the registrable domain (public suffix list shipped with hostd) in bold, a QR code, "Close",
  and a second button the user must press to open it: "Open in Steam browser" in Home, the overlay and shim-l3
  (hostd then hands `steam://openurl/<url>` to Steam, L0, with the URL re-serialised from the parsed WHATWG URL)
  or "Open in new tab" in the web UI (`noopener,noreferrer`). The sheet is a confirm (warning text, focus on
  "Close", input ignored for the first 1 s) the first time per plugin and destination host, and again whenever
  the URL has a query or fragment or is longer than 200 bytes. A confirm accepted in Home or the overlay is
  remembered for that plugin and host in `state.json` until uninstall; one accepted on the web UI, a remote
  device or shim-l3 approves only that call. Resolves `{opened: true}` when the user pressed the open button,
  else `{opened: false}`.
- `ui.navigate` (Phase D): §5.6; `path` any string. A path that opens a route or a Steam page needs a user
  activation within 2 s, which it consumes (else `EPERM`); one that opens nothing needs none and is `{}`. A route
  is checked before the activation is consumed: `EINVAL` when no renderer shows the plugin or last ran a menu entry or
  command of it (which comes first), `EBUSY` when no
  window can show the page. It is then pushed as `route.open {plugin, id}` (§8.2) to where the plugin was last used,
  if that is Home, the overlay, or Steam with the route mounted, else to every Home and overlay connection (the
  web UI draws no pages). A Steam page is handed to Steam as its `steam://` URL, as the openUrl sheet does.
  `{back: true}` needs no activation: each open route page of the plugin closes as B closes it, a `route.close
  {plugin, id}` push to the connection showing it (§8.2), and with none open nothing happens. `{closeSideMenus:
  true}` closes Steam's side menus (§7.3) when the plugin was last used in Steam (its dialog target is shim-l3): it
  needs a user activation of the plugin within 2 s (else `EPERM`) and uses it once, whether a call consumed it or
  not, without consuming it, so a `Navigate` can come before or after it; it pushes `sideMenus.close {}` to the shim; anywhere else it does nothing, and so does shim-l3 while its
  route point is paused.
- `backend.call` (Phase D): §5.5; `args` and `kwargs` exclude each other, and the params keep to the inline
  payload rule (`EQUOTA`).
- `actions.run` (Phase D): §12; `id` is an action id (`EINVAL`), `stdout` and `stderr` are at most 64 KiB each.

### 5.4 Network egress (`net.fetch`)

- `url`: `https://` only, ≤ 2,048 bytes, no userinfo; the host is a name (an IP literal → `EINVAL`) and must
  equal one of the manifest's `network` hosts or a hostname (not group) entry of its `media` (ASCII
  case-insensitive, no subdomains); a `when` host only while its toggle is true (its stored value, or its
  `default` when none is stored; else `EPERM`); port 443 only (an explicit `:443` is accepted, any other port →
  `EINVAL`).
- The resolved IPs must be public (reject loopback, private, link-local, CGNAT, multicast, unspecified,
  unique-local v6, mapped v4): a name with any other address → `ENET`, and nothing is sent. hostd connects to
  the vetted IP (no re-resolve); TLS verification always on (system roots).
- No redirects followed automatically (3xx returned to the plugin, which may fetch the `Location` only if it
  is an allowed host).
- `method`: GET (default), HEAD, POST, PUT, PATCH or DELETE (else `EINVAL`). `headers`: object of name →
  string, ≤ 64 headers and ≤ 16 KiB, names unique ASCII case-insensitively (else `EINVAL`). Header names are
  RFC 9110 tokens (`` ^[!#$%&'*+.^_`|~0-9A-Za-z-]{1,256}$ ``); values are visible ASCII, space and tab, with no
  CR, LF or NUL (else `EINVAL`). `Host`, `:authority` and the other pseudo-headers come only from the URL (a
  name starting with `:` → `EINVAL`). Dropped from the plugin's headers: `Host`, `Connection`, `Proxy-*`,
  `Cookie`, `Accept-Encoding`, `Content-Length`, `Transfer-Encoding`, `TE`, `Upgrade`, `Keep-Alive`,
  `User-Agent`. The host sets `Host`, `Content-Length`, `Accept-Encoding: gzip, br` (decoded before limits
  apply; a decoded body's result drops `content-encoding` and `content-length`) and `User-Agent:
  Bathysphere/<hostVersion> (<plugin id>)`, with the Bathysphere release version (0.1.0 for the first release),
  not the host API version. No cookie jar.
- Request body ≤ 768 KiB in encoded form (the §5.2 inline rule); response body ≤ 5 MiB after decoding, ≤ 50 MiB with
  `saveTo` (else `EQUOTA`, nothing returned or saved); timeout ≤ 30 s (default 15 s) → `ETIMEDOUT`; DNS, connect or TLS failure
  → `ENET`; at most 8 fetches in flight per plugin (`ERATE`).
- The body is returned inline only when its encoded form is ≤ 768 KiB (§5.2); a larger one → `EQUOTA` unless
  `saveTo` is given. `saveTo` (needs `files.plugin`; else `EPERM`, and nothing is sent): a path under the
  plugin's `files/` dir; the body (of any status) streams to a temp file that is renamed on success and counts
  against the 50 MiB quota; the plugin reads it with `fs.read {path, offset, length}`.
- `net.fetch` is a plugin's only network path, its backend's included (§5.5). WebSockets, other ports, plain
  HTTP, DNS and listening for connections are not offered.

### 5.5 Python backends (Phase D)

A package with `backend` (§3.2) runs that file, unchanged, in a native sandbox (§5.1) beside its runtime
sandbox. The backend gets Decky Loader's interfaces from stand-ins.

- **Interpreter**: CPython 3.14, the version Decky Loader bundles (its builds use 3.14.8), so plugins' C
  extensions load. Every 3.14.x keeps that ABI, so the release pins the newest 3.14 bugfix release (3.14.10) for its
  fixes; never the system's Python, whose version changes with OS updates and breaks C extensions built for one
  ABI. The release build compiles it from source (`installer/release/build-python.sh`, its sources pinned by version
  and SHA-256 in `python-sources.tsv`) into `$prefix/share/bathysphere/python/`: `bin/python3.14`, with every
  stdlib extension module built in and OpenSSL, SQLite, libffi, zlib, bzip2 and liblzma linked statically, their
  symbols hidden so a plugin's C extension that brings its own copy keeps it, which needs nothing from outside
  `python/` but glibc, no newer than the release's glibc ceiling (§9.4); the standard library in
  `lib/python314.zip`, each module's source and its `.pyc` (unchecked hash, so no file time can make it stale),
  stored uncompressed; and an empty `lib/python3.14/lib-dynload/`, which CPython looks for to find its own folder.
  It has `ctypes`, `sqlite3` (with FTS4, FTS5 and R*Tree), `ssl`, `hashlib`, `zlib`, `bz2`, `lzma` and `decimal`. It
  leaves out what a backend cannot use: tkinter, turtle, idlelib, the test suite, and ensurepip and with it pip
  (plugins bring their dependencies in `py_modules/`); and the modules whose library is not pinned: curses,
  readline, `dbm.gnu`, `dbm.ndbm` (`dbm` uses `dbm.sqlite3`), `_uuid` (`uuid` works without it) and
  `compression.zstd`. Changing its version is a host change, and §10.2's budgets are measured on it.
- **Bridge**: `bathys-sandbox --native` (§5.1) execs `python -I -S -B -X utf8 /app/decky/bridge.py`, which runs
  the plugin's `backend` in `DECKY_PLUGIN_DIR` with `sys.path` the standard library, then the stand-ins, then the
  package's directory and `py_modules/`, and provides `decky` and the legacy `decky_plugin` (constants, `logger`,
  `emit`, `migrate_*`), `settings` (`SettingsManager`) and `helpers`; `DECKY_VERSION`, the stand-ins' own constant
  (`v3.3.1`), names the Decky Loader release whose API they follow. The bridge speaks the §5.2 envelope (plus `emit`
  and `part`, below) on private copies of stdin and stdout: plugin code, C code and programs get `/dev/null` as
  stdin and the backend's stderr as stdout, whose lines hostd adds to the plugin's log at level `warn` under §5.2's
  limits (the 50 lines per second are the plugin's, frontend and backend together); hostd reads at most 64 KiB of it
  a second, so a backend that writes more waits on its output. `print()` goes to the stand-in's `plugin.log`.
- **Files**: the backend sees Decky's layout, which many backends hard-code. `<name>` is the `name` in the
  package's `plugin.json` (kept in a fork), else the manifest `name`; it must be one path segment (no `/`, not
  `.` or `..`, no control characters, at most 255 bytes), else the package is refused at pack and install:
  - `~/homebrew/plugins/<name>` (`DECKY_PLUGIN_DIR`): the package, read only;
  - `~/homebrew/settings/<name>`, `~/homebrew/data/<name>`, `~/homebrew/logs/<name>` (`DECKY_PLUGIN_SETTINGS_DIR`,
    `DECKY_PLUGIN_RUNTIME_DIR`, `DECKY_PLUGIN_LOG_DIR`): `data/plugin-data/<id>/decky/settings`, `runtime` and
    `logs`, read-write; the stand-in's `plugin.log` is capped at 1 MiB with one rotation;
  - `/tmp` (read-write) and the declared `homeRead` and `systemRead` paths (read only); nothing else of the home
    folder;
  - with `files.plugin`, `/app/files`: the plugin's `files/` dir (§5.3), read only, where the bridge reads the
    responses `saveTo` saved (Network, below).

  `HOME` and `DECKY_USER_HOME` are `/home/<user>`, `DECKY_HOME` `~/homebrew`, `USER` and `DECKY_USER` the user's
  name. The three dirs share a quota of 50 MiB and 16,384 entries: the exec sets `RLIMIT_FSIZE` to the space left at
  start, and hostd sums them with `lstat`, never following a symlink, at start (`spawn_backend` refuses a backend
  over the quota with `SpawnError::OverQuota`) and every 10 s. An entry that goes during a sum (the backend writes
  meanwhile) is not skipped, since a folder renamed away would take what it holds out of it: the sum starts over,
  10 times at most. A sum that fails twice in a row (the second at once) counts as over the quota (fail closed).
  Over the quota hostd stops the backend and suspends the plugin, without restarts ("<name> stopped because its
  files take more than 50 MiB and was turned off …", as a crash suspension says it, §4), until the user turns it on
  again in Home; a start still over the quota suspends it again.
- **Import**: when `~/homebrew/settings/<name>` or `~/homebrew/data/<name>` exists at a fork's first start, Home
  offers once to import them (§4.1 `import.decky`; for a local package `fork.local` comes first, since nobody checked
  which Decky plugin it is). After the user confirms,
  hostd copies regular files from those two folders only, read-only and without following symlinks (`openat2`
  with `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS`), within the quota, into the backend's settings and runtime dirs.
- **Lifecycle**: the backend starts and stops with its plugin's runtime sandbox (§4: lazy start, 60 s idle stop,
  `background: true` from session start; a fork whose `_main` works in the background declares `background`,
  as its porting report says). hostd's first line is `init` with `env`, exactly `HOME`, `USER`, `DECKY_USER`,
  `DECKY_USER_HOME`, `DECKY_HOME`, `DECKY_PLUGIN_DIR`, `DECKY_PLUGIN_NAME` (`<name>`), `DECKY_PLUGIN_VERSION` (the
  manifest `version`), `DECKY_PLUGIN_AUTHOR` (the manifest `authors` joined with `, `), `DECKY_PLUGIN_SETTINGS_DIR`,
  `DECKY_PLUGIN_RUNTIME_DIR`, `DECKY_PLUGIN_LOG_DIR` and `DECKY_PLUGIN_LOG` (`<log dir>/plugin.log`), as above (the
  stand-ins set `DECKY_VERSION` themselves; an `init` with another set of keys is a protocol violation),
  `api_version` (`plugin.json`'s, left out when it has none), `backend` and `programs` (the manifest's) and `actions`
  (each declared action's id mapped to its command line, §12). The bridge imports the
  plugin, awaits `_migration`, sends `ready` (within 10 s, else a crash), then runs `_main` as a task while it
  serves calls; `decky.call` invokes that arrive before `ready` wait for it, in order. hostd starts the backend
  first and the runtime beside it, sends a `backend.call` on at once (also one the runtime makes while it starts),
  and sends `activate` once both are ready; a declared `homeRead` or `systemRead` path is bound only while its
  permission is granted. `api_version` 1 or more gets
  an instance of `Plugin`; 0 or none the class itself as `self`. A lifecycle method that raises or times out is
  logged to `plugin.log`, and the lifecycle goes on. `shutdown` (or end of input) runs `_unload` (2 s), and
  `{"t":"shutdown","uninstall":true}` then `_uninstall` (2 s); the bridge then exits 0. hostd stops the backend once
  its runtime is gone, with `uninstall` when the plugin is uninstalled while it runs (a stopped one is not started
  for it), and kills one that has not exited 2 s after those hooks' time. A crash of either process, or a missing
  `ready`, ends both and is one crash of the plugin (§4): they restart together under the backoff.
- **Calls**: the frontend's broker method `backend.call {method, args?} | {method, kwargs} -> any` (`args` for
  `callable`, `kwargs` for `callPluginMethod`, §5.6) reaches the backend as the invoke `decky.call` with the same
  params. `method` is looked up on the `Plugin` instance (or class) and may be async; anything not callable answers
  `ENOENT`, an exception `EPLUGIN` with message `<Type>: <text>`, and a result JSON cannot carry `EPLUGIN`.
  `decky.call` has no timeout (backends run installers and backups in a call); its params follow the §5.2 inline
  rule. A reply, and the `backend.call` result that carries it, may exceed that rule up to 16 MiB encoded: the
  sender writes `{"t":"part","id","data"}` lines of at most 768 KiB whose `data`, joined in order, is the value's
  compact JSON text, then the reply (or result) with `"v":null`, and the receiver parses the joined text as `v`; a
  larger reply fails with `EQUOTA`. A `part` whose id names no pending call or invoke is a protocol violation, and
  the joined text keeps §5.2's nesting rule for the line it completes (else that reply fails with `EINVAL`). hostd
  holds at most 16 MiB of one backend's parts at a time (a part past that fails its reply with `EQUOTA`), does not
  parse the joined text but sends it on in parts of its own (the runtime parses it), a value over the inline rule
  from a `reply` line too, and writes a reply's lines at the pace the runtime reads them (each once at most 4 MiB of
  hostd's lines wait for it; with 8 MiB waiting, a runtime counts as not reading and is killed, a crash), so a
  backend whose replies come faster waits on its output. A `reply` whose invoke is not
  pending is dropped and counted (`lateReplies`). A `backend.call` the backend can no longer answer fails with
  `ETIMEDOUT` when the plugin was stopped (§4), else with `EPLUGIN`; where the backend does not run (§5.1) it is
  `ENOTSUP` with the reason.
  `await decky.emit(event, *args)` sends `{"t":"emit","event":<name>,"args":[…]}`, `event` 1–256 characters without
  control characters (bathys-proto's tables, which the bridge carries as `bathys_unicode.py`, generated with them,
  whatever the interpreter's Unicode version); hostd delivers it to the frontend as the invoke `backend.event {event,
  args}` while the frontend runs (else it is dropped); at most 64 wait for the frontend's reply at a time, and an emit
  past them is dropped with a line in the plugin's log (under §5.2's limits). The bridge sends no line §5.2 or this
  section forbids: emit args or broker-call params over the inline rule raise `EQUOTA` in the plugin, an event name
  outside its rule and emit args that would nest the delivering invoke past 128 levels raise `EINVAL`, and a reply
  that would nest past them answers `EPLUGIN`. The backend's own broker calls are checked as the frontend's, its own
  `backend.call` is `EPERM`; the bridge makes `net.fetch`, `fs.delete` and `actions.run`, and a fork's backend any
  other through `bathysphere.call(method, params)` (the bridge's `bathysphere` module: the result, or `HostError` with
  the host's code).
- **Network**: no socket reaches anything (§5.1). HTTPS goes through `net.fetch` (§5.4): the bridge replaces
  `urllib.request`'s handlers and `requests`' adapter when the plugin imports them and provides a client-only
  `aiohttp` stand-in; every redirect hop is checked again, and a plugin's own TLS settings are ignored. A client's
  missing or longer timeout becomes 30 s. Each request asks for `saveTo` a new file under `files/fetched/`, which the
  bridge reads at `/app/files`, deletes (`fs.delete`, again after `ERATE`) and hands back to the plugin unchanged, so
  a body over the inline rule works too, within §5.4's 50 MiB for a saved body and the 50 MiB of `files/`; small bodies take the same
  way, since `saveTo` always saves. hostd empties `files/fetched/` before a backend starts, so a body saved for one
  that stopped meanwhile does not stay. Without `files.plugin`, `net.fetch` refuses `saveTo` before it sends anything
  (`EPERM`), the bridge sends the request again without it, and from the first such request that is not refused as
  well, it sends every request inline; no request is sent twice. Inline, a body over the inline rule fails with
  `EQUOTA`, and the porting report says to add `files.plugin`. Raw sockets, servers, WebSockets, `http://`, LAN or
  localhost services and other ports are genuine incompatibilities.
- **Programs**: a backend runs only its `programs`, as the user, inside its sandbox and scope. A program that
  needs what the sandbox leaves out (the session bus, PipeWire, X11, other processes, sockets, Flatpak's own
  sandbox) does not work there, and the porting report says so.
- **Root**: Decky's `root` and `debug` flags are ignored; the backend never runs as root. A process the backend
  starts with `subprocess` or `asyncio.create_subprocess_exec` (not `shell=True`, `create_subprocess_shell` or
  `os.system`) whose argv equals a declared action's command line (§12; the program by absolute path, or by its
  basename when the action's program is in `/usr/bin` or `/usr/sbin`) runs as that action instead: the bridge sends
  `actions.run {id}` and returns its exit code and output as the process's, written where the plugin pointed the
  process's stdout and stderr (`truncated` is not passed on); input the plugin gives it is dropped, since the
  action's stdin is `/dev/null`. An `actions.run` error ends the process with exit code 126 and `<code>: <message>`
  on stderr. Other root work (Python writing system files, hardware: §11) is a genuine incompatibility the porting
  report names.

### 5.6 Decky frontends (Phase D)

A fork's frontend is its unchanged source built by `bathys-plugin build --decky` (and `pack --decky`) into the
package's one `main.js` (§3.1; with a `backend`, `build` also copies the fork's `plugin.json` and `package.json`, from
which backends read their version as from a Decky package (4 corpus plugins, EnhancedGV among them), the `.py` files
beside its manifest, `py_modules/` and what `defaults/` holds, which goes to the package root as Decky's build puts it
(a file already in the package refuses the build), as they are, and warns of each other folder, which it leaves out; `pack --no-build`
takes any file of such a package but a compiled one): esbuild, production React 18.3 with
react-reconciler, `react` and `react/jsx-runtime` resolved to React, `@decky/ui`, `@decky/api`, `decky-frontend-lib`
and `react-dom` to `@bathysphere/decky` (their `dist/logger` to a `Logger` whose `log`, `debug`, `warn` and `error`
write to the console) and `scheduler` to its microtask scheduler, the plugin's own tsconfig JSX settings,
`__PLUGIN_NAME__` and `__PLUGIN_VERSION__` defined (from `plugin.json` and `package.json`), dynamic `import()` bundled
in (the runtime still loads one module, §5.2), and imported images (png, jpg, jpeg, webp) as `asset:` references, one
from outside `assets/` copied to `assets/<its path>`, and imported CSS files, their local `@import`s bundled in, and Sass files (`.scss`, `.sass`), compiled first, as
stylesheets added to the stand-ins' `document.head` when their module runs, or as their text for a default import or a
re-export (as rollup's CSS plugins give it, the importer's parse telling which; §6.9; other imported files, such as
fonts and video, as empty strings). `@bathysphere/decky` exports every name the corpus (§10.2) imports; importing any
other fails the build
(esbuild's "No matching export"). A `require` a bundled library looks for and does without (localforage, moment) is a warning, not an error as in an
SDK plugin's bundle. A globals module sets `window` and `self` (= `globalThis`), `SP_REACT`, `SP_REACTDOM`, `DFL`,
`document` (§6.8 rule 11), minimal `Event`, `EventTarget` and `CustomEvent`, `localStorage` (each item the `storage`
key of its name, holding its
string; read before the plugin's modules run when the manifest requests `storage`, and written through), `fetch` (on
`net.fetch`; with an aborted `signal` it rejects with the signal's reason and leaves the answer), `AbortController`,
`AbortSignal` (`abort`, `timeout`, `any`) and `DOMException` (the runtime's when it has one), `DOMParser`
(`parseFromString` reads HTML into detached elements searched and read as element trees are, with the document's
`head`, `body`, `title`, `querySelector(All)`, `getElementById` and `getElementsByTagName`; no script runs, nothing
loads, and `src` and `href` are the attributes as written; HLTB for Deck and SteamGridDB use these), `SteamClient`, `open` (an `http:` or `https:` URL through `Navigation.NavigateToExternalWeb`, anything
else through `Navigation.Navigate`, so a `steam://` URL of the reviewed list below opens its page), `navigator` with
`language` and `languages` (the init `locale`, §5.2; 11 corpus plugins read them, EnhancedGV for its store
language), `requestAnimationFrame` and `cancelAnimationFrame` (a frame is a 16 ms timer: the sandbox draws none; 16
corpus plugins), `innerWidth` and `innerHeight` (§6.8 rule 11), `LocalizationManager` with
Steam's name of the language (`m_rgLocalesToUse`, from the init `locale`) and its texts: `m_mapTokens.get` and
`LocalizeString` ask `steam.texts.get` for a key the first time it is read, and the plugin's surfaces draw again when
texts arrive,
`IntersectionObserver`, `ResizeObserver` and `MutationObserver` (§6.8 rule 11), `Intl` with `DateTimeFormat` and
`NumberFormat` (below), and `Audio`, `XMLHttpRequest` and `getComputedStyle`, whose constructors and functions throw
`ENOTSUP`.

- **Renderer**: a react-reconciler host config whose instances are plain records, Decky components being host types
  of their own name; every update renders in a microtask of the turn that caused it (no Scheduler timers). After
  each commit the host instances that changed since the last one become §6 nodes again (the rest keep theirs) and
  the tree is pushed (`__bathys.pushTree`); the first tree answers `render`. For an instance whose `render` has
  `format: "elements"` (§5.2), and its modals, they become element-tree nodes (§6.8) instead, each keyed by its host
  instance id (a text over 4 KiB in pieces keyed `<id>.<n>`), and refs, `document` and `window` follow §6.8 rule 11:
  a Decky component (a forwardRef rendering its host type, whose React key it takes) draws the React content of its
  props, and a string over 4 KiB in a prop of kind `node` (§6.8 rule 9) as text in pieces, in slots named by their
  path, after its children (one in a prop or list field of another kind is cut to 4 KiB and logged, as no slot holds
  it); every function prop gets a handler id of its own, so one function on a press
  prop and another prop keeps its press (§6.8 rule 6); a `Dropdown`'s options travel with their position as `data`,
  `selectedOption` the selected one's (−1 for none), and its `onChange` gets the plugin's option at the `data` it
  receives; a `ConfirmModal`'s `onOK`, `onCancel` and `onMiddleButton` close the modal after the plugin's (or
  alone, for a button it shows without one), as Steam's do. Attribute values are written as React DOM writes them
  (a boolean of `aria-*`, `data-*` and `draggable` as text, another `""` or left out), and an attribute over 4 KiB
  but a `data:` URL is cut to 4 KiB and logged, once per element and prop. A `style` element's `dangerouslySetInnerHTML` is its text. The
  document's stylesheets go out with `ui.styles` (§6.9) at most every 600 ms, again after an `ERATE`, and
  only for a plugin with the element look. The SDK will use this renderer and component map for a plugin with the element
  look (§3.2; future code), so its surfaces outside Steam get the same simplified §6 drawing. hostd validates every
  tree (§6.3, §6.8), so the renderer skips the SDK's own §6
  pass. A keyed element's host instance id is the §6 `key` of the first
  focusable node it draws (else its first node), unique in the tree and kept while React keeps the element; a
  `video` always gets one. On other instances, a ref holds an element shown in place (`isConnected`, an
  `offsetParent`, an empty box) whose DOM methods do nothing, which holds no other element (`querySelector` finds
  none, `contains` is false) and,
  as a video, has enough data (`readyState` 4), in a document with no element focused and the plugin's window as its
  view: the host owns focus, layout and playback (§6.6), so a plugin's own visibility and stall checks see its
  element shown and playing (EnhancedGV's gallery). `activate` runs the `definePlugin` callback (with a `ServerAPI`
  for decky-frontend-lib plugins); `render`
  of a new instance mounts its `content`; `surface.closed` unmounts it; `deactivate` unmounts everything and calls
  `onDismount`. An error React does not catch, or a tree the runtime refuses (`pushTree` throws), fails that
  `render` with `EPLUGIN`, so the host draws its error card; after the first tree the push is dropped and
  `ui.refresh` called, whose `render` fails the same way. A modal that fails closes. `init` gains `utcOffsetMin`
  and `utcOffsets`, the device's UTC offsets (§5.2), for the local `Date` methods (the sandbox has no time zone):
  the globals module's `Date` reads the runtime's latest (a `zone` line replaces them when the device's time zone
  changes) in its local getters and setters, `getTimezoneOffset`, a constructor or
  `Date.parse` given local fields or a date and time without a zone, `toString`, `toDateString`, `toTimeString` and
  the `toLocale…String` methods; `Date.now`, the UTC methods and `toISOString` are unchanged.
- **`Intl`**: the engine has none, so the globals module brings `Intl.DateTimeFormat` and `Intl.NumberFormat`
  (`format`, `formatToParts`, `resolvedOptions`, `supportedLocalesOf`), and the `toLocale…String` methods of dates and
  numbers on them, with a table generated from CLDR for Steam's languages, European Portuguese and British, Australian
  and Canadian English. Another region gets its language's nearest (`de-AT` German's, `en-IN` Australian English's);
  another language falls back to the next one asked for, then to the init `locale`. They write what Chromium does for
  a date's common fields and its styles, and for decimal, percent and currency numbers (a rare mix of fields may
  differ in order or punctuation), in the device's time zone, UTC or a UTC offset. `resolvedOptions().timeZone` is
  the device's offset, not its name, and asked for again means the device's zone. A time zone by name, a range, the
  options they do not have (units, compact notation, sign display, other rounding) and `Intl`'s other members throw
  `ENOTSUP`.
- **Components** (→ §6 node on §6 instances, while element trees carry them by name, §6.8; what the Decky prop
  receives back):
  - `PanelSection` → `section`; `PanelSectionRow` → its children; `Focusable`, and a `div` holding controls →
    `row` (`flow-children` `horizontal`, `row` or `right`) or `column`; a `Focusable` with `onActivate`, `onClick`,
    `onOKButton`, `onSecondaryButton` or `onOptionsButton` around no focusable node → `card`;
  - `ButtonItem`, `DialogButton` (`Primary`, `Secondary`) → `button`, `label` and `description` as text beside
    it, or, when enabled and around an image (a thumbnail, as in EnhancedGV's gallery strip), a `card` with what it
    holds; a click-like event;
  - `ToggleField`, `Toggle`, `DialogCheckbox` → `toggle`; a boolean;
  - `SliderField` → `slider` (`notchLabels` → `notches`, the first 32; `showValue`/`editableValue` →
    `valueLabel`); a number;
  - `DropdownItem`, `Dropdown` → `select` (options by index, a placeholder option when none is selected, at most 64
    with the selected one or the placeholder among them); the option object;
  - `TextField` → `textField` (`bIsPassword` → `secret`); `{target: {value}}`;
  - `Field` → `field`, or `listItem` when it has `onClick` or `onActivate`;
  - `Spinner`, `SteamSpinner` → `progress` with `value: null`; `ProgressBar*` → `progress`; `Marquee` → `text`
    with `wrap: false`;
  - text elements (`div`, `span`, `p`, `h1`–`h6`, `strong`, `br`, `li`) → one `text` per block, in pieces of at
    most 4 KiB; `img` → `image` (§6.4); any element with `dangerouslySetInnerHTML` → `richText` with its HTML (its
    first 256 KiB), which hostd sanitises (§6.4), and its readable stops make a `Focusable` around it no `card`
    (9 corpus plugins, EnhancedGV's descriptions, reviews and news among them);
  - `showModal` (`ConfirmModal`, `ModalRoot`) → a second React root opened with `ui.modal.open`, which gives the
    element `closeModal` and returns `{Close, Update}`; a plugin has one modal (§5.3), so another `showModal`
    closes the first; when the host closes it (B, or its surface closing), its first `ModalRoot`'s or
    `ConfirmModal`'s `onEscKeypress`, else `onCancel`, runs before it unmounts; `showContextMenu(menu)` opens its
    `Menu` the same way, as the plugin's one modal, which shim-l3 shows through Steam's context menu (§6.8) and
    other renderers as a modal, and a `MenuItem` → `button` whose press runs `onSelected` and closes it, even when
    it has none or it throws;
  - `ConfirmModal` → a `section` titled `strTitle` with `strDescription`, its children and OK and Cancel buttons
    (`strOKButtonText`, `strCancelButtonText`; no Cancel with `bAlertDialog`, OK `danger` with
    `bDestructiveWarning`, disabled by `bOKDisabled` and `bCancelDisabled`) that run `onOK` or `onCancel`, then
    `closeModal`;
  - gamepad props of a `Focusable` drawn as `card`, buttons, toggles, selects and a `Field` drawn as `listItem`:
    `onOKActionDescription` → `actionLabel`; `onSecondaryButton` and `onOptionsButton` → `actions.secondary` and
    `actions.options`, labelled by their `…ActionDescription`, else More and Options; labels are cut to 32
    characters. A `Focusable` around controls drops its gamepad props; the reserved buttons stay the host's (§6.6);
  - `video` → `video` (§6.4); not drawn on §6 instances, and counted by the porting report, but carried in element
    trees (§6.8, where a `canvas` stays blank and an `audio` silent): `svg` (react-icons included; the manifest's
    PNG is the plugin's icon, §6.7), `canvas`, `audio`, `style`, `className` and `style` props, Decky layout props
    and the class maps' tokens;
  - any other component draws its children, its text a run of its own, and the porting report lists it; the map
    grows in the order the corpus (§10.2) uses components.

  Phase D gives `slider`, `select` and `textField` `disabled?` and lets a `listItem` without handlers be a
  readable focus stop (§6.1 lists them with the code).
- **APIs**:
  - `callable(name)(...args)`, `call(name, ...args)` and `serverAPI.callPluginMethod(name, kwargs)` →
    `backend.call` (§5.5); `addEventListener` and `removeEventListener` → its events;
  - `toaster.toast` → `toasts.show`; `fetchNoCors` → `net.fetch`; `Navigation.NavigateToExternalWeb` →
    `ui.openUrl`; `Navigation.Navigate(path)` → the broker method `ui.navigate {path} -> {}` (no permission): a
    declared route's path opens that route (§7.3), even where a Steam page has the same path; else a Steam page on
    the reviewed list below (a game's page, its store page, the library, the store, the settings pages) opens at L0
    through its `steam://` URL without more consent; either needs a user activation of the plugin within 2 s, which it
    consumes (§5.3; else `EPERM`); any other path does nothing and needs none. `Navigation.NavigateBack()` →
    `ui.navigate {back: true}`: the plugin's open route page closes as B closes it, in Steam (shim-l3 goes back from
    it), Home or the overlay; with none open it does nothing (16 corpus plugins call it, mostly from a back button on
    their pages, CSS Loader and Audio Loader among them). `Navigation.CloseSideMenus()` → `ui.navigate
    {closeSideMenus: true}`: Steam's side menus close once per user activation of the plugin, within 2 s of it,
    before or after a `Navigate` that uses it up; without one, while the route point is paused, or where the plugin was last used on L1, it
    does nothing (57 corpus plugins call it, most as they open a page, 18 only after other actions). `Router` is
    `Navigation`, whose other methods do nothing; its `RunningApps` is `[]`, and `MainRunningApp` and `WindowStore`
    are undefined (no game running);
  - a path matches a route's `path`, or a pattern of the list below, when it has as many `/`-separated segments, each
    equal to the pattern's, or any non-empty value for a `:name` segment (bathys-proto's `navigate`). A route opens
    with those values as its ctx `params` (§5.2), which `useParams()` returns (`{}` outside a route); a route already
    open renders again when they change. It opens where the plugin was last used, the renderer of the press (the
    dialog target, §5.3): Home and the overlay get a `route.open {plugin, id}` push (§8.2) and draw the page
    full-screen (§8.3); in Steam, shim-l3 gets it while the route is mounted there (§7.3); from the web UI, which
    draws no pages, or from Steam while the route point is paused, every Home and overlay window does, else the call
    fails with `EBUSY` ("open Bathysphere Home to see this page"), and when a user action asked for it, that action is
    spent on a host dialog of the plugin where it was pressed saying so (one per press), and the route keeps the
    path's values as its `params` for when Home's Pages opens it (§8.3); with no renderer showing the plugin it is
    `EINVAL`. Both are checked before the activation is consumed (§5.3 step 4);
  - the reviewed list of Steam pages, from the corpus (§10.2; at Decky's plugin database `d2e3ba8`, 129 plugins): 31
    plugins pass paths to `Navigation.Navigate` and 17 to `Router.Navigate`; those that name a Steam page name a
    game's page (`/library/app/<appid>`, 8 plugins), the library (`/library` and `/library/home`, 2) and settings
    pages (`/settings/developer` and `/settings/system`, 1); 2 more open a game's page or its store page with
    `window.open` of a `steam://` URL, which the list accepts as a path too. `{appid}` is a Steam app id (digits,
    1–4294967295; any other value opens nothing) and `{page}` the URL name of a settings page:

    | Path | Page | URL |
    |---|---|---|
    | `/library/app/:appid` | the game's page | `steam://nav/games/details/{appid}` |
    | `steam://nav/games/details/:appid` | the game's page | `steam://nav/games/details/{appid}` |
    | `/library` | the library | `steam://open/library` |
    | `/library/home` | the library | `steam://open/library` |
    | `steam://store/:appid` | its store page | `steam://store/{appid}` |
    | `/store` | the store | `steam://store` |
    | `/settings/:page` | a settings page | `steam://open/settings/{page}` |

    `:page` is one of Steam's settings routes, with the URL name in parentheses where it differs: `system`, `internet`
    (`network`), `storage`, `bluetooth`, `display`, `power`, `audio`, `controller`, `keyboard`, `customization`,
    `accessibility`, `notifications`, `friends`, `downloads`, `cloud`, `ingame`, `compatibility`, `gamerecording`,
    `home`, `library`, `store`, `developer` (not `security`, `family`, `account` or `internal`). Other Steam pages the
    corpus opens (a game's achievements, Steam's component zoo) open nothing;
  - `useQuickAccessVisible()` → whether the plugin's Quick Access tab is open;
  - `definePlugin`'s `content`, under its `titleView` when that holds a component (§6.8 rule 14), is the plugin's Quick Access tab (`contributes.quickAccessTabs` `main`), listed in
    the Bathysphere tab (§7.3) and also drawn on L1 (§3.4);
  - `definePlugin`'s `storePageSections` maps `contributes.storePageSections` ids to components the same way, drawn on
    the game's store page (§7.4); a fork's store-page content goes there, never into the store's own page;
  - `definePlugin`'s `gamePageSections` (named as the SDK's, §6) maps `contributes.gamePageSections` ids to
    components, each drawn in its section with the section's ctx (`{appid, name, isShortcut, installed}`, §5.2) as
    props: Steam's page in its sub-slot (§7.3) and the game's page on L1. This is where a fork's game-page content
    goes, since what a `/library/app/:appid` patch, `afterPatch` or a global component would put into Steam's page
    cannot run (rules 2 and 10): `routerHook.addPatch("/library/app/:appid", …)` is accepted and not run (decided
    in D1 with EnhancedGV's fork, whose store panel moved there; a stand-in that runs such patches on a host-made
    skeleton of the page, for forks that keep theirs, waits for the corpus measurement);
  - `routerHook.addRoute(path, …)` → the route of the `contributes.routes` entry with that `path`; a library
    context-menu patch → a `contributes.libraryContextMenu` entry (the porting report lists its `afterPatch`), which runs
    the function of its id in `definePlugin`'s `libraryContextMenu` with the game's ctx, and may open a page (§5.3);
  - `SteamClient` and the §7 stores → `steam.call` and `steam.store.get`, only for entries of the
    plugin-callable list (§7.2); any other name rejects with `EPERM`. `SteamClient.<Ns>.<Register…>(callback, …)`
    sends the arguments but the callback (a function argument) and returns `{unregister()}` at once, as Steam does;
    each `steam.callback` runs the callback of its handle, one that came before its handle waits for it, and
    `unregister()` sends `steam.unregister` (a refused registration's `EPERM` is logged). Steam's older
    `System.RegisterForOnSuspendRequest` and `System.RegisterForOnResumeFromSuspend` (6 and 11 corpus plugins; not
    in the L2 contract, and off the list) register the listed `User.RegisterForPrepareForSystemSuspendProgress` and
    `User.RegisterForResumeSuspendedGamesProgress` instead, so a fork needs `steam.shim` and `system.info`, and run the
    callback once a sleep or wake without arguments (no caller reads any): on the entry's first progress since one in
    state Invalid (0) or Complete (1). Unlike Steam's, the sleep one comes when Steam starts preparing the sleep, the
    wake one when Steam starts resuming its games after waking, both through hostd while the plugin runs, so Steam
    does not wait for them. `SteamClient.Apps.SetCustomArtworkForApp(appid, base64, format, type)` writes the image to a
    file in `files/`, calls `steam.artwork.set` and deletes the file, and `ClearCustomArtworkForApp(appid, type)` calls
    `steam.artwork.reset`, with Steam's types 0 to 4 as `grid`, `hero`, `logo`, `wide` and `icon`, one call
    after another; both need `steam.artwork`, the first `files.plugin` too, and neither `steam.shim`. The second undoes
    the plugin's own change only;
    `appStore` and `collectionStore` are there for a manifest with `steam.apps.read` only, since defined ones break
    plugins that test for them. Plugins read them while they render, so they are a copy of `steam.apps.list` and
    `steam.apps.library`, read before the plugin's modules run and again when a surface opens, at most once a minute:
    the games installed on this device, with non-Steam ones under `steam.shortcuts.read`, the rest of the library
    when `steam.apps.library` answers (else what it gave last), and the game of a game-page section (of one never
    installed here, the name is Steam's, or empty when Steam gives none). A read that takes more
    than 2 s at the start goes on after it. `appStore` has `GetAppOverviewByAppID`,
    `GetAppOverviewByGameID`, `allApps`, `GetLocalizationForStoreTag(tag)` and `GetVerticalCapsuleURLForApp(overview)`
    (the cover); `collectionStore` has `GetCollection("hidden")` (`{id, allApps, apps}`; other collections undefined)
    and `BIsHidden(appid)` (the collection's `apps` a set of app ids, as Steam's). An overview is one object per app, with `appid`, `display_name`, `app_type` (1, or
    1073741824 for a non-Steam game; the host does not know Steam's others), `installed`,
    `local_per_client_data.installed`, `BIsShortcut()`, `BIsModOrShortcut()` and, when known, `size_on_disk`,
    `rt_last_time_played`, `minutes_playtime_forever` and, from `steam.apps.library`, `store_tag`,
    `review_percentage_with_bombs`, `steam_deck_compat_category`, `vr_only`, `rt_purchased_time` and `BIsBorrowed()`.
    `SteamClient.Apps.RegisterForAppDetails(appid, callback)` calls back once, from `steam.apps.details`, with `unAppID`,
    `strDisplayName`, `iInstallFolder` (0, or -1 for a game not installed or not Steam's), `strCompatToolName` and a non-Steam
    game's `strShortcut…` fields; never for an app the host does not know. Steam's other fields are undefined in both.
    The other stores are not defined;
  - Decky's class maps (`staticClasses`, `gamepadDialogClasses` and the others the corpus imports) → class tokens
    (§6.8 rule 8); `findClass`, `findClassModule` and `classMap` search Steam's modules and stay `ENOTSUP`;
  - genuine incompatibilities, named by the porting report: other route patches,
    `addGlobalComponent` (until its own step, §6.8 rule 10), `afterPatch`, `findModule*`, `findInReactTree` on
    Steam's tree, `executeInTab`, `injectCssIntoTab`, portals into Steam, `WebSocket` (§5.4);
  - small helpers (`sleep`, `joinClassNames`) work as their names say, and `GamepadButton` numbers Steam's buttons as
    @decky/ui's typings do (a gamepad event's `detail.button`, §6.8 rule 6); not provided yet (throw `ENOTSUP`,
    listed by the porting report): `openFilePicker`, `Intl`'s other members, `Audio`, `XMLHttpRequest`, `createPortal`, and
    every other non-component export (other components: above); `packages/decky/src/unsupported.ts` lists the
    stand-ins' exports that throw.
- **Porting report**: `bathys-port-check <fork-dir>` (`tools/port-check`; `docs/porting-decky.md` is the developers'
  guide) builds the fork with `build --decky` and reports in four parts. Unsupported: the frontend's `src/`, read with
  TypeScript's parser, for imports of those exports, the globals above, a ref's `click()`, `getContext()`,
  `execCommand()` and `innerHTML` assignment, other route patches, `addGlobalComponent`, `executeInTab` and
  `injectCssIntoTab`, and `SteamClient` methods off the plugin-callable list or writes `steamWrites` leaves out, each with
  its file and line; and whatever throws `ENOTSUP` while it draws. It runs `dist/` in `@bathysphere/fake-host` (vm
  mode; no backend, which the report says when the plugin calls one), each Quick Access tab, route and game-page
  section rendered once with `format: "elements"` (appid 570 for game-page sections and every route `:param`); an
  `activate` that fails is reported and draws nothing. Falls back in Steam: components shim-l3 draws as a `div` (not in
  `element-components.json`, a modal or menu component outside one, or a Steam component a shipped anchor pack's
  `elements` point does not look up, named by the pack's bundler) and class maps those packs leave as written. Dropped
  by hostd's checks: what bathys-proto's `check_elements` and `check_css` drop from each tree and `ui.styles` sheet
  (through plugin-cli's wasm), a tree they refuse, a `ui.styles` set refused whole and §6.9 rule 4's totals; not the
  document count (§6.8 rule 3), the delivered size with `doc`s or rich text, which hostd's sanitiser reads. Turned
  off by the paint budget: shim-l3's budget (§6.8 rule 15) on each checked tree drawn as plain elements in Chromium
  with the checked CSS, Steam's components as plain boxes, so an estimate (not measured without Playwright's
  Chromium). It exits 0 when it finds nothing, 1 when it finds something and 2 for usage or a failed build.

## 6. UI trees

JSON tree. Every node: `{"type": "...", "key"?: string, ...props, "children"?: [nodes]}`. The root of every
surface tree and every modal tree is a `panel`, and `panel` appears nowhere else. Only `panel`, `section`,
`row`, `column`, `list`, `tabs` and `card` have children; other nodes may carry an empty `children` array.
`list` children are `listItem`s; `listItem` may also appear elsewhere. Handler props hold string ids
`h:<n>` that the SDK maps back to functions; the host returns them in `ui.event.handler`. `key` is
required on `video`, `mediaGallery` and on a `section` with `collapsible: true`, and `key`s are unique within a
tree (else the tree is invalid). A `card` with `onClick`, `actions` or `details` must not contain focusable nodes
(else the tree is invalid). Trees hostd delivers to renderers differ from plugin trees only as §6.2, §6.4 and
§7.1 say (formatted `date`/`number`, `setting` nodes expanded to their control and current value, `data:`
references, sanitised richText, and for shim-l3 no secret `textField` values). The instances in Steam of a plugin
with the element look (a Decky fork's default, §3.2) may carry element trees instead (Phase D, §6.8), whose root is
`elements`; §6.1–§6.7 are about §6 trees unless §6.8
says otherwise.

### 6.1 Node types

| type | props | since | focusable |
|---|---|---|---|
| `panel` | `title?` | v1 | no |
| `section` | `title?`; A: `subtitle?`, `collapsible?: bool`, `defaultOpen?: bool`, `onToggle?` (value: bool) | v1, A | header, if collapsible |
| `row` | `gap?: 0..4`, `align?: start\|center\|end`; B: `wrap?: bool` | v1, B | no |
| `column` | `gap?: 0..4`, `align?: start\|center\|end` | v1 | no |
| `text` | `text?`, `variant?: body\|caption\|heading\|mono\|muted`, `wrap?: bool`; A: `tone?: neutral\|good\|warn\|bad`, `focusStop?: bool`, `date?: int`, `dateStyle?: short\|medium\|long`, `number?: number`; B: `icon?` | v1, A, B | if focusStop |
| `image` | `src`, `alt`, `width?`, `height?`; B: `srcFull?`, `fit?: contain\|cover`, `aspect?`, `size?: thumb\|inline\|hero`, `lazy?: bool`, `zoomable?: bool` | v1, B | if zoomable |
| `divider`, `spacer` | | v1 | no |
| `progress` | `value` (0..1 or null for busy), `label?`; B: `tone?: neutral\|good\|warn\|bad` | v1, B | no |
| `badge` | `text`, `tone?: neutral\|good\|warn\|bad`; B: `icon?` | v1, B | no |
| `button` | `label`, `icon?`, `variant?: primary\|secondary\|danger`, `disabled?`, `onClick`; A: `details?`, `actionLabel?`, `actions?` | v1, A | yes, unless disabled |
| `toggle` | `label`, `description?`, `value: bool`, `disabled?`, `onChange` (value: bool); A: `details?`, `actionLabel?`, `actions?` | v1, A | yes |
| `slider` | `label`, `min`, `max`, `step`, `value`, `valueLabel?`, `notches?: [{value,label}]`, `onChange` (value: number); A: `details?`, `actions?` | v1, A | yes |
| `select` | `label`, `options: [{value, label}]`, `value`, `onChange` (value: string); A: `details?`, `actionLabel?`, `actions?` | v1, A | yes |
| `textField` | `label`, `value`, `placeholder?`, `onChange?` (value: string), `onSubmit?` (value: string), `secret?: bool` | v1 | yes |
| `list` | children of type `listItem` | v1 | no |
| `listItem` | `label`, `description?`, `icon?`, `trailing?: string`, `onClick?`; A: `tone?: neutral\|good\|warn\|bad`, `details?`, `actionLabel?`, `actions?`; B: `date?: int`, `dateStyle?: short\|medium\|long`, `number?: number` | v1, A, B | if onClick, details or actions |
| `tabs` | `tabs: [{id, label}]`, `value`, `onChange` (value: string); children = content of the current tab | v1 | yes (tab strip) |
| `code` | `text`, `copy?: bool` | A | its Copy button, if copy |
| `callout` | `title?`, `text`, `tone?: neutral\|good\|warn\|bad`, `focusStop?: bool` | A | if focusStop |
| `instructions` | `id`, `steps?: [integer]` | A | yes |
| `setting` | `key` | A | yes |
| `video` | `title?`, `poster`, `sources: [{url, type?}]`, `dash?`, `autoplay?: muted\|off`, `loop?: bool` | B | yes (host-owned buttons) |
| `richText` | `html`, `format?: html\|bbcode\|markdown`, `chunk?`, `clamp?` | B | its chunks and Show more (§6.4) |
| `mediaGallery` | `items`, `dwellMs?`, `startIndex?`, `onIndexChange?` (value: integer) | B | yes (host-owned buttons) |
| `card` | `tone?: neutral\|good\|warn\|bad`, `onClick?`, `actionLabel?`, `actions?`, `details?`, `clampLines?: 1..20`; children | B | if onClick, actions or details |
| `chips` | `value`, `options: [{value, label}]`, `onChange` (value: string) | B | yes (one stop per chip) |
| `skeleton` | `shape: lines\|hero\|strip\|bars`, `count?: 1..12` | B | no |
| `tags` | `items: [string]` | B | no |
| `field` | `label`, `value?`, `date?: int`, `dateStyle?: short\|medium\|long`, `number?: number` | B | no |

### 6.2 Prop rules

v1 nodes (unchanged unless noted):
- `gap` integer 0–4. `tone` neutral, good, warn or bad (default neutral). `disabled` default false.
- `image.src`: `asset:<package path>` (relative to the package root, ending `.png`, `.jpg`, `.jpeg` or `.webp`),
  `data:image/png|jpeg|webp;base64,<padded standard base64>` (the whole URL ≤ 256 KiB), or (Phase B) an
  `https://` URL ≤ 2,048 bytes with no userinfo and no port (§6.4). `alt` required (may be `""` for
  decoration). `width`/`height`: logical pixels 1–4,096. Every raster image reaches renderers only re-encoded
  (§6.4).
- `progress.value`: number 0–1, or `null` for busy (the only place `null` is allowed in a tree).
- `text.wrap` (default true): `false` keeps the text on one line, cut with an ellipsis.
- `icon` (button, listItem, badge, text): a name from §6.7 or an `asset:` path as for `image.src` (png, jpg, jpeg,
  webp). On `text` it is drawn before the text.
- `slider`: `min` < `max`, `step` > 0, `value` in [`min`, `max`]; `notches` ≤ 32 with values in range.
- `select.options`: 1–64 with unique `value`s; `value` is one of them. `tabs.tabs`: 1–12 with unique `id`s;
  `value` is one of them.
- `textField {secret: true}`: renderers mask the value; hostd never logs its `ui.event` values and never sends
  its `value` to shim-l3 (§7.3).

Phase A:
- `text`: at least one of `text`, `date`, `number`; `date` and `number` exclude each other. `date`: integer Unix
  seconds 0–253,402,300,799, formatted in the init `locale` and the device time zone as a date only
  (`dateStyle` default medium: en `Nov 27, 2026`; short `11/27/26`; long `November 27, 2026`). `number`: finite,
  formatted with the locale's grouping and decimal separator, rounded half away from zero to at most 2 fraction
  digits, trailing zeros dropped. With `text` present as well, `text` contains `{}` exactly once and the
  formatted value replaces it. hostd does the formatting before delivery (ICU4X with built-in CLDR data), so
  renderers never format and delivered trees carry only `text`. `focusStop: true` makes a readable stop (§6.6).
- `section`: `subtitle` ≤ 4 KiB like any string. `collapsible: true` draws a header that is a focus stop; A
  toggles it. `defaultOpen` (default true) applies only the first time a key is seen; after that the open
  state is kept per (surface instance `inst`, key) across re-renders and pushes: by hostd from `onToggle`, and
  without `onToggle` by each renderer itself. Closed sections draw no children and their children are not
  focusable. `onToggle` reports the new state.
- `details` (toggle, slider, select, listItem, button; card in Phase B): `{title, body, lines?}` (dialog limits
  of §5.3). Y (Options) opens a host-drawn details dialog; legend "Details". A node with `details` must not also
  have `actions.options`.
- `actionLabel`: 1–32 chars, the A legend for the focused node.
- `actions`: `{secondary?: {label, handler}, options?: {label, handler}}` with at least one key; `label` 1–32
  chars; X runs `secondary`, Y runs `options`. At most 2 actions per node; they count toward the handler limit.
- `code`: `text` drawn monospace with line breaks kept and long lines wrapped. `copy` (default true) adds a
  host Copy button. When the user presses it, the renderer writes `text` to the clipboard and reports the copy
  with `copy.done {plugin}` (§8.2; on L3 the shim op of the same name), which starts the 60 s `clipboard.write`
  lockout (§5.3). No permission is needed and the plugin is not told. shim-l3 draws the button only where
  writing the clipboard works in Steam's SharedJSContext (§7.3). When `copy` is true, `text` must not contain
  code points of General_Category Cc (other
  than LF and TAB) or Cf (else the tree is invalid). After a Copy the host shows the toast "Copied text from
  <plugin name>. It is not a reviewed instruction." The administrator and "Downloads or runs code" banners of
  §3.2 are drawn above the node when its text would trigger them.
- `callout`: `title` ≤ 80 chars; `text` required; `focusStop` default false.
- `instructions`: `id` must be one of this plugin's `contributes.instructions` ids (else the tree is invalid).
  `steps` (1–12 unique 0-based indexes into that instruction's steps) chooses which steps the card shows, in
  manifest order (default all). Drawn as a button with the instruction's title (and the administrator mark when
  `admin`); A opens the host-drawn "Run this yourself" card (§8.3), built from the installed manifest, never from
  the tree; the plugin cannot change any of its text.
- `setting`: `key` must be one of this plugin's `settings` keys (else the tree is invalid). hostd delivers it
  expanded from the installed manifest and the setting's current value: `{type: "setting", key, label,
  control, value, min?, max?, step?, options?, homeOnly?}` (`homeOnly` for a `when` toggle, §3.2). An expanded
  `setting` also meets the manifest rules for settings: `key` matches `^[a-zA-Z][a-zA-Z0-9_]{0,31}$`, `label`
  and each option's `value` and `label` are 1–64 characters of text, and a `text` setting's `value` is at most
  1,024 characters of text (no control characters, and a non-empty one is not only whitespace); otherwise the
  delivered tree is invalid (`invalid-prop` at that prop; for an option at `options/<i>/value` or
  `options/<i>/label`). A bare `{type: "setting", key}` stays valid. The host draws the control (toggle,
  slider, select or text) with the label and value. A change is a user action, sent with `ui.setting` (§8.2)
  and handled like `plugin.settings.set`, which then sends `settings.changed`. The plugin gets no handler and
  cannot set the value itself. When one of the plugin's settings changes, hostd delivers again the newest tree
  of every open instance and modal that shows it, converted with the current values; a change that lands while
  a tree is being converted is not lost, a first tree (`surface.open` result, `modal.open`) is converted again
  before it is sent, and a pushed tree is delivered and then delivered again. When a new tree carries the same
  setting with the same `control` at the same place, renderers update its control in place, so a slider drag or
  a text edit in progress goes on; a text setting being edited keeps what the user typed and sends it with
  `ui.setting` when editing ends. On L3 a `setting` with `homeOnly` is drawn as the host line "Change this in
  Bathysphere Home".

Phase B:
- `image`: `srcFull` follows `src` rules and is used by the fullscreen viewer. `fit` default contain. `aspect`
  `^[1-9][0-9]{0,2}:[1-9][0-9]{0,2}$`. `size`: thumb (96 logical px tall), inline (container width, height by
  aspect or intrinsic), hero (full width, height clamp(190 px, 34% of viewport height, 620 px)); `size` and
  `width`/`height` exclude each other. `lazy` (default true): loaded when within one viewport of being visible.
  `zoomable`: A opens a host fullscreen viewer of `srcFull` or `src`; B closes it.
- `video`: `poster` follows `image.src` rules and is required; `sources` 1–8 `{url, type?}` with `url` an
  `https://` URL ≤ 2,048 bytes and `type` a MIME type ≤ 128 bytes; `dash` an `https://` URL of an MPD
  manifest; `autoplay` default muted; `loop` default false.
- `richText`: `html` 1 B–256 KiB; `format` default html; `chunk` 0 or 80–2,000 chars per readable stop
  (default 1,100; 0 = no readable stops); `clamp` 1–50 lines.
- `mediaGallery`: `items` 1–64, each `{kind: "image", key, thumb, full, title?}` or `{kind: "video", key, thumb,
  poster, sources, dash?, title?}` (image fields follow `image.src`, video fields follow `video`); item keys
  unique; `dwellMs` 1,000–60,000 (default 5,000); `startIndex` a valid index (default 0); `onIndexChange`
  reports the index the user selected (left/right on the hero, A on a thumbnail); the dwell's advance and a
  video's end move the gallery without reporting it.
- `card`: `clampLines` clamps the card's text to that many lines with a fade. `chips`: `options` 1–12 with unique
  `value`s and labels of 1–32 chars; `value` is one of them; the host shows the new selection at once and then
  sends `onChange`. `skeleton`: an animated placeholder; `count` default 3. `tags`: `items` 1–64 strings of 1–64
  chars, drawn as wrapping pills. `field`: `label` 1–80 chars, `value` any string, drawn as one label/value row.
- `listItem` and `field` accept `date`, `dateStyle` and `number` under the `text` rules: the formatted value
  replaces the single `{}` in `description` (listItem) or `value` (field), or becomes that prop when it is
  absent. A `field` has at least one of `value`, `date`, `number`.

Handler ids: `h:<n>`, `n` decimal without leading zeros, 0 ≤ n ≤ 2^53−1 (JavaScript's
`Number.MAX_SAFE_INTEGER`). The SDK numbers handlers from one per-plugin counter that is never reset, so ids
are fresh on every render. hostd forwards a `ui.event` only for an id present in the newest or the previous
tree it delivered for that surface instance (else `EINVAL` to the renderer); the SDK resolves ids from the same
two trees. Trees travel whole (no diffs). The host re-renders only on `surface.open`, `ui.refresh`, a ctx
change (§5.2) and its own `render` invokes; the SDK may re-render after a handler on its own (`autoRefresh`).
hostd forwards at most 10 trees/s per surface instance, and at most 4/s to shim-l3; a newer tree replaces one
still queued (latest wins), and dropped pushes are not errors. `ui.refresh` is limited to 4/s per surface
instance (`ERATE`).

### 6.3 Limits

Validated by the host before drawing; a violation draws an error card (plugin name and the first error's
JSON pointer) instead of the tree. The SDK may check the same rules first and fail the render with `EPLUGIN`.

| Limit | Value |
|---|---|
| nodes per tree | ≤ 2,000; nodes parsed from richText do not count |
| depth | ≤ 32, the root is depth 1 |
| any string (values and keys) | ≤ 4 KiB, except data URLs in props that follow `image.src` rules (`image.src`, `image.srcFull`, `video.poster`, `mediaGallery` `thumb`/`full`/`poster`; each ≤ 256 KiB including the prefix) and `richText.html` (≤ 256 KiB); in delivered trees `text.text`, `listItem.description` and `field.value` may be up to 128 B longer (the formatted `date`/`number` that replaced `{}`), and no other string may grow |
| serialized tree (compact JSON) | ≤ 512 KiB; ≤ 960 KiB when the tree contains richText |
| delivered tree (after formatting and sanitising, §6.4) | ≤ 2 MiB; one richText `doc` ≤ 512 KiB |
| keys | unique within a tree |
| handler props | ≤ 500 occurrences, counting onClick, onChange, onSubmit, onToggle, onIndexChange and each actions handler |
| remote image URLs | ≤ 200 distinct per tree (image src and srcFull, video poster, gallery thumb, full and poster, richText images and clip posters; in delivered trees the `doc`'s block and inline `img` `src` and `clip` `poster`) |
| per richText | ≤ 2,000 parsed nodes, ≤ 50 images, ≤ 10 clips, nesting ≤ 16 (deeper content is flattened) |
| mediaGallery items | ≤ 64 |
| playing videos | ≤ 1 per surface (starting one pauses the other); richText clips do not count |
| actions | ≤ 2 per node |

### 6.4 Remote media and rich text

Fetching:
- Every plugin-supplied raster image is re-encoded by the media worker (§5.1) before any renderer decodes it:
  `asset:`, `data:` and remote sources, icons, posters, gallery thumbs, the Quick Access tab icon and the
  consent-prompt icon. The only exception is `@steam-media` images that shim-l3 loads directly inside Steam. In
  delivered trees hostd replaces every `data:` image URL with `data-sha256:<64 lowercase hex>`, the SHA-256 of
  the whole data URL.
- Renderers never fetch a remote URL themselves, with two exceptions: inside Steam, shim-l3 loads
  `@steam-media` hosts directly (images and video), and the web UI plays `@steam-media` video directly (Video
  below). Every other remote image is fetched by hostd (https, port
  443, public IPs, ≤ 10 MiB, up to 3 redirects whose targets are also on the plugin's `media.images` list, 15 s
  timeout; at most 4 fetches at a time and 20 per second per plugin; excess requests queue and are dropped when
  no delivered tree contains them any more), re-encoded, cached (§2) and served. egui and the web UI get
  re-encoded copies through `/plugin-assets/` (raster assets) and `GET /media/<plugin id>?u=<percent-encoded
  URL or data-sha256 reference>` (§8.1); shim-l3 gets them through `media.get` (§7.1), which it turns into a
  `blob:` URL revoked on unmount, made in its own context (SharedJSContext), which outlives Steam's windows (the
  desktop window closes when Big Picture opens, and Big Picture may close and open again).
- hostd serves a media URL only while it appears in a tree (or a richText document) of that plugin that is
  currently delivered to some renderer, and only if its host is on the plugin's `media.images` list (directly
  or as a group member) and, for a hostname that is also a `when` network entry, only while that toggle is
  true (a toggle with no stored value has its default); a `data-sha256:` reference only while that data URL is
  in such a tree or in the plugin's delivered CSS (§6.9). Otherwise it answers 404 and the renderer draws the
  placeholder. The rule is checked again
  for every redirect hop and before a cached image is served, so turning the toggle off stops cached images
  too. Renderers fetch a plugin's refused images again after one of its settings changes.
- A remote URL whose host is not allowed does not invalidate the tree: the renderer draws the placeholder (a
  neutral box with the `alt` text) and nothing is fetched. A failed fetch or decode draws the same placeholder.

Video:
- Sources and DASH manifests must be on `media.video` hosts (`@steam-media` in v1.1). Only renderers that may
  load those hosts directly play video (shim-l3; the web UI with a `media-src` CSP listing the group members);
  egui draws the poster.
- DASH: manifest ≤ 1 MiB, static, SegmentTemplate only, duration ≤ 3,600 s, ≤ 4,000 segments, `$Number%0Nd$`
  width ≤ 12; every segment URL resolves to the manifest's host. The manifest and its segments are fetched
  without credentials or a referrer and without following redirects (a redirect fails that fetch).
- Ladder: `sources` in order (the first the renderer can play), then `dash`, then the poster. A source that shows
  no frame within 12 s is skipped; 40 s without reaching playback ends at the poster. A user's explicit selection
  retries a failed video once.
- Muted autoplay only while ≥ 50% of the video is visible and the surface is visible; it pauses below that.
  Audio only after the user unmutes (X). No native `controls`. Never `Element.requestFullscreen`; fullscreen is
  a host top layer inside the renderer's own window.

Rich text (hostd sanitises; renderers draw):
- hostd converts `format` bbcode or markdown to HTML with its fixed converters, parses HTML with a linear-time
  HTML5 parser (html5ever class; no regex parsing), decodes entities to a fixed point before any URL check, and
  maps the result onto a fixed node set. Renderers receive that sanitised document (`doc`) in place of `html` and
  `format` and never see the HTML. No renderer uses `innerHTML`, `dangerouslySetInnerHTML` or any other HTML
  sink.
- The delivered tree has each `richText` replaced by `{type: "richText", key?, chunk, clamp?, doc}` (`chunk`
  with its default filled in). `doc` is `{v: 1, blocks: [Block]}` (schema `schemas/richtext-doc.schema.json`,
  `bathysphere.richtext-doc/1`). Block is one of `{t: "p", align?, inl: [Inline]}`, `{t: "h", level: 1|2|3,
  align?, inl}`, `{t: "ul"|"ol", items: [[Block]]}`, `{t: "quote", blocks: [Block]}`, `{t: "pre", text}`,
  `{t: "hr"}`, `{t: "table", rows: [{cells: [{th: bool, inl: [Inline]}]}]}`, `{t: "img", src, alt, w?, h?,
  align?}` and `{t: "clip", sources: [{url, type?}], poster?, align?}`; `align` is `left`, `right`, `center` or
  `justify` (an image's or clip's is the alignment of the paragraph or heading it was split from, and renderers
  place it in a line aligned so, as a browser does); `w`/`h` are the attribute strings. Inline is one of `{t: "text", s, b?, i?, u?, strike?, sup?, sub?, code?}` (flags are
  `true` when present), `{t: "br"}`, `{t: "a", href, inl: [Inline]}` and `{t: "img", src, alt}`. One `doc` is
  ≤ 512 KiB as compact JSON and a delivered tree ≤ 2 MiB; a larger one draws the error card.
- Elements kept: `p br hr h1 h2 h3 h4 h5 h6 b strong i em u s sup sub ul ol li blockquote pre code table thead
  tbody tr td th a img video source picture span div` (`h1`–`h2` map to level 1, `h3`–`h4` to 2, `h5`–`h6` to
  3; `picture` keeps its `img`). Removed with their content: `script style iframe object embed form svg math
  template noscript head title meta base link input button textarea select`. Any other element is unwrapped
  (its children are kept). A paragraph, heading or inline element that holds a `video` is taken apart into
  blocks, as a clip does not run in a line: its text and images before and after the clip become paragraphs of
  their own (Steam's descriptions put their "animated graphics" in spans in headings), and each part, the clip and
  any image block included, keeps the element's `text-align` (a clip of a centred heading is centred).
- Attributes kept: `href` (on `a`; `https://` only, else the link is dropped and its text kept), `src` (on
  `img`: media.images rules; on `video` and `source`: media.video rules; else the element becomes alt text or
  is dropped), `poster` (image rules), `alt`, `title`, `width` and `height` (`^[0-9]{1,4}%?$`), `type` (on
  `source`, ≤ 128 bytes), and `style` reduced to `text-align: left|right|center|justify`. Everything else is
  dropped, including `class`, `id`, `on*`, `data-*` and `srcset`.
- Links are activatable only when the plugin holds `ui.openUrl`; otherwise they draw as plain text. A renderer
  sends `link.open` (§8.2) with the link's `href`; hostd checks that it is a link in the `doc` it delivered for
  that instance and runs the `ui.openUrl` flow (§5.3), with the press as the user activation. Renderers never
  open links themselves.
- Clips (`video` inside richText) are forced muted, autoplay, loop and playsinline, play only from
  `media.video` hosts, pause off-screen, and become their poster (or are left out) where video cannot play.
- Focus: the document is split at block boundaries into readable stops of at most `chunk` chars (a longer block
  splits at the last space before the limit; outside the overlay, a paragraph or heading first at the last blank
  line, else line break, in the second half of the limit). A on a stop with one link opens it; with more, it opens a
  host list of that stop's links (legend "Open link"). With `clamp`, only the first `clamp` lines show, followed by a
  "Show more" stop.
- BBCode tags mapped: `[b] [i] [u] [s] [strike] [h1] [h2] [h3] [p] [hr] [list] [olist] [*] [quote] [code]
  [noparse] [url] [url=…] [img] [table] [tr] [th] [td]`; other tags stay as text. Markdown: CommonMark 0.31
  plus GFM tables and strikethrough; raw HTML in Markdown is shown as text.
- `schemas/fixtures/richtext/sanitise/` pairs inputs (`<case>.html`, `<case>.bbcode`, `<case>.md`) with the
  expected `<case>.doc.json` for the media hosts in its `media.json`; hostd's sanitiser must produce each `doc`
  exactly, and every renderer draws them. `schemas/fixtures/richtext/valid` and `invalid` hold documents the
  `doc` rules accept and refuse. `schemas/fixtures/ui-trees/delivered/` holds delivered trees (the shared valid
  trees as hostd delivers them, plus expanded settings and limit cases), and `delivered-invalid/` those that
  must draw the error card at the pointer and code its `expectations.json` gives; `validate_delivered` and
  every renderer are tested against both.

### 6.5 Renderers and fallbacks

Three renderers draw §6 trees with the same focus rules: egui in `bathys-overlay` (Home and overlay; the
primary goal-1 L1 renderer), `packages/renderer` in the web UI (built with all features, bound only when
enabled), and shim-l3 inside Steam (L3 surfaces, using Steam's own components; it also draws element trees, §6.8).

| Node | egui (Home, overlay) | web UI | shim-l3 (in Steam) |
|---|---|---|---|
| remote image | through the media worker | through the media worker | `@steam-media` direct; others through the media worker |
| video | poster | plays `@steam-media` | plays `@steam-media` |
| mediaGallery | images only; video items as posters | full | full |
| richText | text and images; clips as posters | full | full |
| every other node | full | full | full |

A renderer that cannot draw a node draws its fallback (video becomes its poster, mediaGallery becomes its
images, richText clips become posters, any other node a host line "Not available here") and never drops
focusable content. shim-l3 also replaces `textField {secret: true}`, `setting` nodes with `homeOnly` and bare
`setting` nodes with host lines (§6.2, §7.3). One logical px (§6.2) is (renderer width / 1,280) CSS px, so 1 at
1,280 px and 1.5 at 1,920 px. Inside Steam it is a twentieth of Steam's own text size in its main window (0.8 CSS px
for Steam's 16 px), so body text matches Steam's: Steam keeps its text in fixed CSS px and zooms its whole page for the
screen (2.56 on a 4K TV).

### 6.6 Navigation and buttons

- D-pad/arrow keys move focus spatially between focusable nodes; A/Enter activates; B/Escape goes back (closes
  the topmost of: fullscreen viewer, select popup, host dialog, modal, then the surface); LB/RB or Q/E switch
  tabs; a focused slider changes with left/right by `step`, with D-pad repeat (400 ms delay, 50 ms interval).
  X (key X) runs `actions.secondary`; Y (key Y) runs `actions.options` or opens `details`. Letter keys act as
  buttons only while focus is not in a text field.
- The host draws a footer legend for the focused node: A with `actionLabel` (or the host's default for the
  type), X and Y with their labels, Y "Details" for `details`. Readable stops (`text`/`callout` with
  `focusStop`, richText chunks) have no A action and no A legend.
- B, Guide, QAM, Menu and the D-pad directions are host-reserved; plugins never receive raw buttons or
  directions. Only host-owned galleries (`mediaGallery`, a video in fullscreen) consume left and right, and up
  and down while fullscreen.
- `mediaGallery` (host-owned): A plays/pauses a video item or opens an image fullscreen; X mutes/unmutes a video;
  Y toggles fullscreen; B leaves fullscreen; left/right on the hero select the previous/next item; the thumbnail
  strip is a horizontal focus row with the selected thumb centred; fullscreen shows a hint bar with title and
  position. Stills advance after `dwellMs`; a playing video advances only when it ends; nothing advances in
  fullscreen; a single item loops.
- Focus is restored by `key` (or path) across re-renders. If the focused node is gone, focus moves to the next
  focusable node in reading order, else the previous one. A focused stop is scrolled into view, centred.

### 6.7 Icons

`icon` names (drawn in the node's text colour; §6 trees carry no SVG, element trees can, §6.8): `add`, `remove`,
`check`, `close`,
`chevron-left`, `chevron-right`, `chevron-up`, `chevron-down`, `external-link`, `copy`, `refresh`, `settings`,
`info`, `warning`, `error`, `help`, `search`, `filter`, `edit`, `trash`, `download`, `upload`, `lock`,
`unlock`, `eye`, `eye-off`, `link`, `terminal`, `folder`, `file`, `image`, `video`, `play`, `pause`, `stop`,
`volume`, `mute`, `fullscreen`, `thumbs-up`, `thumbs-down`, `star`, `clock`, `calendar`, `news`, `globe`,
`home`, `gamepad`, `battery`, `bolt`, `cpu`, `gpu`, `fan`, `thermometer`, `deck-verified`, `deck-playable`,
`deck-unsupported`, `deck-unknown`.

### 6.8 Element trees (Phase D)

A plugin whose manifest `look` is `elements` (§3.2; a Decky fork's default) is drawn inside Steam from element trees:
its own HTML and SVG elements with their inline styles and class names, the stand-ins' components by name (§5.6),
which shim-l3 draws as Steam's own, and its CSS (§6.9). That is how a fork looks as it does on Decky: identical, with
its CSS. Its surfaces in Home, the overlay and the web UI, and every
surface of a plugin with the `bathysphere` look, keep §6 trees. Measured on Decky's plugin database at `d2e3ba8`
(128 plugins, the template left out): inline `style` in 107 plugins (on Decky's components in 77), `className` in
118 (Decky's class maps in 113), plugin CSS in 47, react-icons in 118, inline `svg` in 28, refs with DOM methods in
33. 84% of the plugins use nothing outside `createPortal`, `url()`, `@font-face` and `@import` in CSS, CSS on
Steam's UI outside their own and raw HTML, and 99% nothing outside `createPortal`. Counted by feature category,
these rules cover every drawing feature of 100 plugins (78%), with raw HTML through richText; rule 14 names what
they leave out.

1. **Where.** `render` carries `format: "elements"` for an instance of such a plugin that shim-l3 opens while its
   `elements` point is healthy (§5.2, §7.3): the Quick Access panel, game-page sections and route pages. Their
   modals and context menus (§5.6) take their format, in Steam's main window. The plugin may still answer with a §6
   tree. A Decky fork's
   trees come from the stand-ins (§5.6); an SDK plugin with the element look will use the same renderer and
   component map (future code).
2. **Nodes.** The root is `{"type": "elements", "children": [Node]}`. Trees travel whole, at §6.2's rates (a diff
   format waits for a measured budget that needs one); handler ids follow §6.2. A Node is text `{key, text}`, an
   element `{key, tag, props?, children?, ref?: true, html?}` or a slot `{key, slot, children}`.
   - `key` (1–64 bytes, unique in the tree) is the renderer's host instance id, kept while React keeps the element.
   - `tag` is a lowercase HTML element (rule 4), `svg` or an SVG element inside one (rule 5), or a component
     (rule 9), whose name starts with a capital.
   - An element's `props` are its attributes, named as in HTML and SVG (`class`, `for`, `tabindex`, `stroke-width`:
     the renderer writes React's names so, as React DOM does), and its handlers; a component's are its own. `props`
     hold strings, numbers and booleans (a component's also the JSON rule 9 allows, nested at most 8
     levels), `style` (an object, rule 7) and a handler id `h:<n>` for every function prop. `ref: true` marks a
     node a ref holds (rule 11).
   - `html` is the element's `dangerouslySetInnerHTML` (≤ 256 KiB), kept on an element without children that holds
     flow content (`article`, `aside`, `blockquote`, `caption`, `dd`, `details`, `dialog`, `div`, `fieldset`,
     `figcaption`, `figure`, `footer`, `form`, `header`, `li`, `main`, `nav`, `section`, `td`, `th`; the corpus puts it on
     `div`s only) and dropped elsewhere. hostd sanitises it to a `doc` (§6.4) delivered
     in its place, which shim-l3 draws (on those elements only) inside the element as plain elements (`p`, `h1`–`h3`, `ul`, `img`, …) with
     richText's readable stops (Steam Focusables of at most 600 characters, §6.4's default; A on one opens its first
     link, a click any), so the plugin's CSS styles them (raw HTML stays as it was: 12 corpus plugins).
   - A slot is a component prop that takes React content (a `label`, `description` or `icon`, a tab's `content`),
     only as that component's child; `slot` is the prop's path in its typed shape, `/`-separated (`pages/2/content`).
     shim-l3 draws every slot in a mount of its own (rule 10), wherever Steam puts it (a `Dropdown` option's label
     in Steam's menu).
3. **Limits and checks.** At most 10,000 nodes (slots and texts count, a `doc`'s do not).
   A reference the browser resolves when it paints costs (the elements that paint with it) × (the nodes its target shows,
   those of nested references included, and a text there one node per 64 bytes, rounded up, as it is drawn again; drawn
   once, a text counts one, its size bounded by the tree's); a reference names the largest element with its id in the tree, and one in a
   cycle is dropped, as browsers ignore it. By kind: an `href` paints its target once (a `use`; a `pattern` or gradient
   that takes the children or stops of the one it names; a `textPath`); `fill` and `stroke`, which descendants inherit,
   paint a `pattern` once for every node their element shows (any descendant may inherit them: an author rule can make
   it, over its attribute or inline style) and anything else once (a gradient does not multiply painting); `clip-path`
   and `mask*`, which are not inherited, paint once for their element and once for each descendant that says `inherit`
   (or `var()`, or `all` so) to them, through `use`s too. A `pattern` or `mask`'s contents inherit from where it is and
   are painted wherever it is used, which that count does not see, so an element that holds one names nothing with
   `fill` or `stroke` (what it names may be a `pattern` in another of the plugin's trees). Markers are dropped (rule 5), as are filters (`filter: url(#id)` could name no filter
   element) and `url(#id)` anywhere else (rule 7). At most 100 nodes have `ref`; depth ≤ 56 (the root's children are depth 1), which with props nested at most 8 levels keeps
   a tree line within §5.2's 128; strings ≤ 4 KiB, except data URLs that follow `image.src` (≤ 256 KiB, in an
   attribute or a style value), `html` and a `style` element's text (≤ 256 KiB each); ≤ 960 KiB serialised; at
   most 5,000 handler props; §6.3's media and video limits; delivered, with its `doc`s, ≤ 2 MiB (§6.3). They are
   defaults until §10.2's device measurements set them. hostd checks every tree before delivering it, off its async
   runtime: a plugin's checks (its trees and `ui.styles`) run one at a time, within a quarter of one core on average
   once a second's worth is used, so no plugin holds up hostd or another plugin (a tree of 1 MiB takes about 220 ms
   to check), and a tree still waiting is not checked once a newer one for its instance or modal came; a check that
   fails draws the error card ("the check failed", logged). A node of
   another shape, a missing or repeated `key`, a
   function prop that is not a handler id, a slot outside a component or a limit exceeded draws the error card
   (§6.3; `invalid-tree`, or §6's `duplicate-key`, `invalid-handler`, `string-too-long`, `tree-too-large` and
   `too-many-remote-images` where they fit). Anything else these rules do not allow is dropped (an element with its subtree, an attribute, a prop, a
   handler, a declaration, a CSS rule), unlike an unknown §6 prop, which is an error (Conventions), so a tree stays
   drawable when one part of it is refused; the checks report the first of each kind with where it was (control and non-ASCII characters written `\u{…}`, cut to 80 bytes), and hostd
   logs the first of each kind per sandbox run in the plugin's log. An `id` may repeat (an icon drawn twice). The
   plugin's trees shown in one document (Steam's main window, the Quick Access menu's, a store page's, §7.4) share their ids, and a reference
   names the first element with its id there, wherever it is reached from (hostd puts a Quick Access tab's tree in
   the Quick Access menu's, and game-page sections', route pages' and modals', the Quick Access tab's too, in Steam's
   main window, where shim-l3 draws their slots only; a Quick Access tab's tree with a slot it counts in both, as
   Steam may draw the slot in its main window, a dropdown's menu for one). So hostd counts them as one tree, with
   this
   count (bathys-proto's `count_document`), each time one of them changes, with the trees the document shows: a tree
   joins the count when it is delivered as its instance's or modal's newest, never while it is only checked, and the
   plugin's checks take turns, so the trees counted together are the trees delivered together: a reference names the largest element with
   its id in any of them; together they may show what each shows alone and 10,000 more (what this catches is a
   reference that multiplies across them, not their sizes, and an empty tree adds nothing); and a cycle through several
   trees refuses the document, since Chrome resolves an id to one element and the delivered trees keep their
   references. A change that would take them over, or close such a cycle, draws its tree's error card. Other plugins'
   trees never join, as their ids carry other prefixes. hostd puts at most 8 of a plugin's trees in one document
   (`count_document` refuses more, so a ninth draws its error card): a route page, up to four game-page sections, a
   dialog, a context menu and the host layer, of which Steam's main window holds the most. Eight trees at the size limit, with 61,600 references between
   them, take about 80 ms and 13 MiB in a release build, less than checking one of them (§10.2 measures it on the
   device).
4. **HTML.** Every element of the HTML standard but `script`, `iframe`, `frame`, `frameset`, `object`, `embed`,
   `link`, `meta`, `base`, `template`, `noscript`, `portal`, `math`, `html`, `head`, `body` and `title` (dropped with
   their subtree); another lowercase name but `svg` draws as a `span` with its children. A `form` submits nothing.
   A `style` element is plugin CSS (§6.9): its text, delivered checked as its one text child; its attributes, `html`
   and other children are dropped.
   - Attributes: `class`, `style`, `id`, `title`, `alt`, `role`, `aria-*` (WAI-ARIA 1.2's), `data-*` (not `data-bs-*`
     or `data-bathysphere-*`, the host's), `hidden`, `tabindex`, `width`, `height`, `colspan`, `rowspan`, `draggable`, `dir` and `lang`; `for` on
     `label`; `open` on `details`; on form controls (`button`, `fieldset`, `input`, `meter`, `optgroup`, `option`,
     `output`, `progress`, `select` and `textarea`): `type`, `value`, `checked`, `selected`, `disabled`, `readonly`,
     `placeholder`, `min`, `max`, `step`, `maxlength`, `multiple`, `rows` and `cols`; on `video` `muted`, `loop`,
     `autoplay`, `playsinline` and `poster`. A void element (`area`, `br`, `col`, `hr`, `img`, `input`, `source`,
     `track`, `wbr`) has no children, and a `textarea` keeps its text children only: hostd drops the rest (React throws
     on either), and shim-l3 joins a `textarea`'s texts (a long default text in pieces, rule 3) into its one child.
   - hostd writes every `id` (not empty, without `%`, spaces or control characters, which a URL's fragment would decode or
     strip into another id; another is dropped, as is a reference to one; an id may repeat, rule 3) with the plugin's prefix (`bs` and the first 16 hex digits of the SHA-256 of the plugin
     id, then `-`), and every reference to one these rules keep (`for`, the `aria-*` attributes that name ids,
     `#id` in SVG, `#id` selectors in its CSS), so none names one of Steam's.
   - URLs: `img` `src` follows `image.src` (§6.2, §6.4); `video` `src` and `poster` and a `source` `src` in it follow
     §6.4's video rules, and a `video` `src` whose path ends in `.mpd` is a DASH manifest that shim-l3 plays with the
     renderer's player under §6.4's DASH limits, started once at least half of the video shows and paused while less
     does; a manifest that fails leaves the poster. A plugin's own MediaSource player, which the sandbox cannot run,
     gives its manifest there (EnhancedGV's newest trailers have no other form). An `a` `href` is kept only as an `https://` URL `ui.openUrl` takes and never set on Steam's
     element: activating the link sends `link.open` (§8.2), which runs the `ui.openUrl` flow as a richText link
     does. Every other URL attribute (`srcset`, `action`, `formaction`, `srcdoc`, `background`, `ping`, …) is dropped.
   - An `input` of type `file` or `image` is dropped; hostd delivers one of type `password`, like a `TextField` with
     `bIsPassword`, without its value, and shim-l3 draws the host line "Enter this in Bathysphere Home" in its place
     (§7.3). `-webkit-text-security` is dropped (rule 7); a field drawn to look like a password field is caught
     only by the host bars and catalogue review (rule 13). An `audio` plays nothing
     and a `canvas` stays blank.
   - A `video` sounds only after a user activation: hostd delivers it `muted` until a tree without `muted` comes
     within 2 s of a user activation of the plugin (§5.3; whether it did is decided when hostd reads the tree, not
     when its check runs), and then without it while the plugin's trees leave `muted` out of that `key` with the same
     sources (its `src` and its `source` children's); `play` follows `ui.ref`'s rule.
5. **SVG.** Elements `svg`, `g`, `defs`, `symbol`, `use`, `path`, `rect`, `circle`, `ellipse`, `line`, `polyline`,
   `polygon`, `text`, `tspan`, `textPath`, `linearGradient`, `radialGradient`, `stop`, `pattern`, `clipPath`, `mask`,
   `title` and `desc`; attributes `class`, `style`, `id`, `role`, `aria-*`, SVG's presentation and geometry
   attributes (`alignment-baseline`, `baseline-shift`, `clip-path`, `clip-rule`, `color`, `color-interpolation`,
   `color-interpolation-filters`, `cursor`, `direction`, `display`, `dominant-baseline`, `fill`, `fill-opacity`,
   `fill-rule`, `filter`, `flood-color`, `flood-opacity`, `font-family`, `font-size`, `font-size-adjust`,
   `font-stretch`, `font-style`, `font-variant`, `font-weight`, `image-rendering`, `letter-spacing`,
   `lighting-color`, `mask`, `mask-type`, `opacity`, `overflow`, `paint-order`, `pointer-events`, `shape-rendering`,
   `stop-color`, `stop-opacity`, `stroke`, `stroke-dasharray`, `stroke-dashoffset`, `stroke-linecap`,
   `stroke-linejoin`, `stroke-miterlimit`, `stroke-opacity`, `stroke-width`, `text-anchor`, `text-decoration`,
   `text-overflow`, `text-rendering`, `transform`, `transform-origin`, `unicode-bidi`, `vector-effect`, `visibility`,
   `white-space`, `word-spacing`, `writing-mode`, `x`, `y`, `width`, `height`, `cx`, `cy`, `r`, `rx`, `ry`, `x1`,
   `y1`, `x2`, `y2`, `fx`, `fy`, `fr`, `d`, `points`, `dx`, `dy`, `rotate`, `textLength`,
   `lengthAdjust`, `startOffset`, `method`, `spacing`, `side`, `offset`, `gradientUnits`, `gradientTransform`,
   `spreadMethod`, `patternUnits`, `patternContentUnits`, `patternTransform`, `clipPathUnits`, `maskUnits`,
   `maskContentUnits`, `refX` and `refY`), `viewBox`, `preserveAspectRatio`, and `href` only as `#id` of the same tree (of an
   element the checks keep, as for `url(#id)`). Every attribute value passes rule 7's value check, its `url()` rule
   included. So there is no `foreignObject`, `script`, `image`, `a`, animation element, external `use`, filter
   primitive or `marker` (markers inside markers multiply what one path draws: no `marker-*` attribute or property
   either), and no `pathLength`, which sets a dashed stroke's dash count apart from its size (rule 15). Clips and masks inside clips, masks and patterns multiply it too, however they are spelt, so a `clipPath`,
   `mask` or `pattern` and everything in it take no `clip-path` or `mask` attribute and no `clip-path`, `mask` or `all` property (their
   `-webkit-` forms included; `mask-type` stays).
6. **Events.** A handler prop is `on` and one of `Click`, `DoubleClick`, `ContextMenu`, `Change`, `Input`, `Submit`,
   `Focus`, `Blur`, `KeyDown`, `KeyUp`, `PointerDown`, `PointerUp`, `PointerMove`, `PointerEnter`, `PointerLeave`,
   `MouseDown`, `MouseUp`, `MouseMove`, `MouseEnter`, `MouseLeave`, `Wheel`, `Scroll`, `Load`, `Error`, `Play`,
   `Pause`, `Ended`, `TimeUpdate`, `LoadedData`, `LoadedMetadata`, `CanPlay`, `AnimationEnd`, `TransitionEnd` and
   `Toggle`, or a component's function prop (rule 9). An event sends one `ui.event` (§8.2) for the innermost element
   or component with a handler for it (an enter or a leave, which React gives each element entered or left, for each
   of them), and goes on to Steam's own listeners (shim-l3 stops nothing); its `value`
   (≤ 1 KiB of JSON in UTF-8, escapes counted: a longer `target.value` is cut to fit, never inside a character, else
   the `value` is left out; a lone surrogate, which only the user's typing can hold, is sent as U+FFFD)
   is the event cut down to `type` and those of `target.value`,
   `target.checked`, `key`, `code`, `repeat`, `shiftKey`, `ctrlKey`, `altKey`, `button`, `clientX`, `clientY`,
   `deltaX`, `deltaY`, `scrollLeft`, `scrollTop`, `currentTime`, `duration`, `paused` and `newState` that it has (the
   five from `scrollLeft` to `paused` its target's, beside the event's own). The
   renderer bubbles it through its records as React does, so `stopPropagation` works, and the target's record takes
   its `value`, `checked`, `paused`, `currentTime` and `duration`; `preventDefault` comes too
   late and changes nothing (the host never submits a form or follows a link). Move, wheel, scroll and `TimeUpdate`
   events are coalesced to 10 per second per element (latest wins). The renderer passes a component's handler its
   `value` as it is, or as an event-like object when it is an object or absent; a `value` with a `type` on one of the
   event props above it runs as an element's event does, bubbling through the records around it. A component's handler gets its first
   argument cut down to JSON as its `value` (≤ 1 KiB too: a boolean, number or string as it is, a `Dropdown`'s option
   to `{data}`, its position by §5.6, an event as an element's, anything else or no argument to no `value`, and of a
   gamepad event only `detail.button`, as `{detail: {button}}`). Only
   `Click`, `ContextMenu` and
   `Submit` events and a component's press props (`onClick`, `onActivate`, `onOKButton`, `onSecondaryButton`,
   `onOptionsButton`, `onSelected`) are user activations (§5.3); a load, an animation or a video's time never is.
   hostd takes a `ui.event` as one only when the tree it was drawn from (its `rev`, §8.2) holds its handler as a
   press, so a handler id a newer tree turns into a press does not make an event of an older tree one, and when its
   `value`'s `type`, if it has one, is `click`, `contextmenu` or `submit`. A tree holds a handler id as a press only
   when every prop of it that uses the id is a press prop (one id on `onOKButton` and `onGamepadFocus` is no press).
   A §6 tree the plugin delivers instead (a Decky fork built with an older stand-in) has its presses taken as on any
   §6 surface, with no `rev`, for a handler id no element tree it is shown with holds.
   An event that names no tree, or one hostd no longer holds, still goes to the plugin, as no user activation; hostd
   keeps the newest tree and the one before it, where a tree that took the place of one still queued for shim-l3
   (§7.1) leaves that one out, as it never reached shim-l3.
7. **Inline styles.** `style` maps CSS property names (custom properties too) to strings; the renderer writes
   React's camelCase names and unitless numbers as CSS, as React does. Any property but `-webkit-text-security`,
   `animation-composition`, `view-transition-name`, `will-change`, `animation-timeline`, `scroll-timeline`,
   `scroll-timeline-axis`, `scroll-timeline-name`, `view-timeline`, `view-timeline-axis`, `view-timeline-inset`,
   `view-timeline-name`, `timeline-scope`, `anchor-name`, `anchor-scope`, `position-anchor`, `container`,
   `container-name`, `container-type`, `marker`, `marker-start`, `marker-mid` and `marker-end` (they hide text as a
   password, reach past what rule 15's budget measured (an animation's values added, container units of a container
   larger than the window), name what is outside the plugin's elements, which such global names can reach, or draw
   outside its mounts), no `appearance: base-select` (no
   `base-select` anywhere in a value, so a custom property cannot carry it), no `attr()` with a type, no `anchor()`
   or `anchor-size()`, no `url()`, `var()` or other function in `cursor` (a cursor image is drawn outside the mount), and no
   `url(#id)` but as a value of `fill`, `stroke`, `clip-path` or `mask*` (not in a function, not in a custom property, so
   no `var()` hides one), where rule 3 counts it. Each value is at most 4 KiB (256 KiB with a `data:`
   image), without `\`, `@`, `<`, `>`, `{` or `}`, read with the CSS tokenizer (function names compared decoded) and
   set with `setProperty`, never as text; a value the check writes must read back as itself, or it is dropped. A `url()` is kept only when it is `url(#id)` of the tree or can be
   rewritten to host media: a `data:` image within `image.src`'s rules or an `asset:` path, delivered as its §6.4
   reference, which shim-l3 replaces with the `blob:` URL of the media worker's copy (`media.get`). Inside
   `image-set()`, `-webkit-image-set()`, `src()`, `cross-fade()`, `-webkit-cross-fade()` and `image()` every image
   argument must be a `url()` or a string rewritten so; a `var()`, `attr()` or other function there (`type()`
   included) drops the declaration, as any other `url()` does. `position: fixed` is allowed and confined (rule 10).
   `animation` and `animation-name` (and their `-webkit-` forms) take the plugin's keyframe names (§6.9): every name
   in them takes the prefix (in `animation-name` every ident but `none` and the CSS-wide keywords), and a function
   there but `cubic-bezier()`, `steps()` and `linear()` in `animation` (`var()` and `attr()` included) drops the
   declaration, so no name reaches them unprefixed.
8. **Class names.** `className` passes through as `class`. Decky's class maps (`staticClasses`,
   `gamepadDialogClasses`, `quickAccessMenuClasses`, `appDetailsClasses`, `quickAccessControlsClasses`,
   `appDetailsHeaderClasses`, `scrollPanelClasses`, `gamepadSliderClasses`, `gamepadContextMenuClasses`,
   `gamepadTabbedPageClasses`, `mainMenuAppRunningClasses`, `libraryAssetImageClasses`, `achievementClasses`,
   `basicAppDetailsSectionStylerClasses` and `playSectionClasses`: every one the corpus imports) give for each key of
   `[A-Za-z0-9_]` the token `bs-<map>-<key>` (`bs-gamepadDialogClasses-FieldLabel`). shim-l3 replaces each token, in
   `class` and in the class selectors of plugin CSS (§6.9), with Steam's class name from the pack's `classes.<map>`
   lookup (§7.3), so the plugin never sees Steam's names; where Steam bundles a map's rules into several modules
   (Steam 10397658 has five Quick Access control maps, VR ones among them), with each of their classes: all of them
   in a `class`, `:is(.a, .b)` in a selector, whose specificity is its most specific variant's (one class, or two for
   a composed value `a b`, which is `.a.b`).
   A token shim-l3 cannot map stays as it is (it matches
   nothing of Steam's), and the porting report counts it. Steam's readable names (`DialogButton`, `Panel`,
   `Focusable`, `gpfocus`; 12 corpus plugins write them) pass as written.
9. **Components.** shim-l3 draws Steam's own component where Steam has one: `DialogButton` (`…Primary`,
   `…Secondary`), `Focusable`, `Field`, `ToggleField`, `Toggle`, `DialogCheckbox`, `SliderField`, `Dropdown`,
   `DropdownItem`, `TextField`, `Spinner`, `SteamSpinner`, `ProgressBar`, `ProgressBarWithInfo`, `ProgressBarItem`,
   `Marquee`, `Tabs`, `SidebarNavigation`, `ScrollPanelGroup`, `DialogBody`, `DialogBodyText`, `DialogHeader`,
   `DialogSubHeader`, `DialogFooter`, `DialogControlsSection` and `DialogControlsSectionHeader`; `Menu`, `MenuGroup`
   and `MenuItem` through Steam's context menu (a modal whose tree is one `Menu`, §5.6, while no host dialog of the
   instance is open, else through Steam's modal manager: the host bar first, then the menu's label on one line, the
   items in a capped mount and Steam's cancel item with the cancel text on one line; an item Steam hides the menu for
   is the stand-ins' to close, and the host closes it if it is still open a second later; Steam hiding it any other
   way, B or a tap outside, closes it at once through hostd; elsewhere a menu item is Steam's dialog button, as
   Steam's item needs its menu; Steam exports no submenu item, so a group is its label, as text, then its items);
   `ModalRoot` and
   `ConfirmModal` through Steam's own modal manager (a `ModalPosition` in a `ModalRoot`). Each is found by a lookup of the pack's
   `elements` point (§7.3): the component itself, or, for the dialog parts Steam makes with a factory that leaves no
   marker in their code (`DialogBody`, `DialogBodyText`, `DialogFooter`, `DialogSubHeader`, `DialogControlsSection`,
   `DialogControlsSectionHeader`), their readable class, which shim-l3 draws a `div` with, as Steam's component does
   (a heading of level 3 for the two headers); `ProgressBarItem` is Steam's `ProgressBarWithInfo`. Decky's own
   components (`PanelSection`, `PanelSectionRow`, `ButtonItem` and the stand-ins' others) are host-written
   equivalents, built from Steam's components and class names to their public props, never from Decky's code,
   and so are `Button` (Steam's `Focusable`: Steam's focusable button is made by a factory too) and
   `SimpleModal` (Steam's `ModalRoot` with the host's close; Steam does not export its own). Props: per component, those of
   `crates/bathys-proto/element-components.json`, a reviewed allowlist written from §5.6's map
   and the components' public prop names, which review checks against the public typings at compat-ci's pinned
   `decky_frontend_lib` revision (`tools/compat-ci/sources.json`; names and kinds only). A `Focusable`'s
   `id` (kind `id`) follows rule 4's, with the plugin's prefix. A prop that navigates, opens a URL, takes focus or handles raw buttons (`SidebarNavigation`'s `route` and
   `link`, `focusOnMount`, `onButtonDown`) is left out unless rule 12 maps it; others are dropped. `style` and
   `className` follow rules 7 and 8; the `on…ActionDescription` props and a `ConfirmModal`'s button texts are strings
   (no corpus plugin passes them anything else), so nothing the plugin draws reaches Steam's footer or a modal's
   buttons. Numbers are bounded from the corpus's values with headroom (a `SliderField`'s `notchCount` 0 to 100, the
   one count Steam loops over, `min`, `max`, `value`, `resetValue` and a notch label's `value` within ±1,000,000, a
   notch label's `notchIndex` 0 to 1,000, `step` and `minimumDpadGranularity` 0 to 1,000,000; a `Marquee`'s `speed`
   and `fadeLength` 0 to 1,000 and `delay` 0 to 60; any `indentLevel` 0 to 8: kinds `number:<lo>..<hi>` in
   `element-components.json`); one past them is dropped. Steam's slider walks no steps (its D-pad moves are clamped,
   its snapping and its `validValues` check arithmetic, a `step` of 0 continuous), so any range and step within those
   bounds reach it as given; a `SliderField`'s `validValues` is one of `all`, `range` and `steps`, the words Steam
   reads (a kind `=word|word…`), and Steam does not read `minimumDpadGranularity` (it takes `dpadStep`). hostd delivers a component the allowlist does not name as a `div` with its
   children (its props and slots dropped). A component whose lookup does not resolve on a build draws as a `div`
   with its children, and health names it (§7.3). An element-tree modal always closes: B and a tap outside it close
   it at once through hostd (`surface.close`), whatever `bCancelDisabled`, `bDisableBackgroundDismiss` or
   `onEscKeypress` say, and shim-l3 never hands Steam the plugin's `onEscKeypress`, `bCancelDisabled` or
   `bDisableBackgroundDismiss`; its `onEscKeypress`, else `onCancel`, runs from `surface.closed` (§5.6). shim-l3 gives
   Steam's modal component, the first one of the tree when it is a `ConfirmModal` or a `ModalRoot` (another tree goes
   in Steam's `ModalRoot`), the host's close as its `onCancel` (and `ModalRoot`'s `closeModal`), so Steam's every way
   to cancel it, Escape and a `ConfirmModal`'s Cancel button too, is that close. A `ConfirmModal`'s OK and middle
   buttons send their handlers (§5.6, the stand-ins then close it through hostd), so Steam's `closeModal` is a no-op
   for them. A `ModalRoot` keeps its other props (`onOK`, `bAllowFullSize`, `bOKDisabled`, …); neither modal gets the
   plugin's `className` or `modalClassName`, which would sit on Steam's containers outside its mounts. An error while
   an element-tree modal is drawn closes it at once in the same way; a slot has an error boundary of its own (Steam may
   draw it in a root of its own), which draws nothing of it after an error.
10. **Mounts and layers.** Every mount the host makes for a plugin in Steam (a panel, a section, a page, each slot,
    the content of every modal component or menu, the layer below) is a host element with
    `contain: layout paint` and `isolation: isolate`, set inline with `!important`, around an element that carries
    `data-bs-plugin="<plugin id>"`. A `position: fixed` element is placed in its mount, and nothing the plugin draws
    paints outside it (a shadow at the mount's edge is clipped too). Every element-tree modal, menu and layer has a
    host bar outside its mount with the plugin's icon and name, which the plugin can neither cover nor style (a
    modal's comes first in its dialog, before a `ConfirmModal`'s title in the header Steam draws, so nothing the
    plugin draws is above it; and since each part the plugin draws in a modal scrolls in a box of its own, at most 8% of
    the window's height for a title, 16% for a description and 40% for the content, or 64% for a `ModalRoot`'s content,
    which is alone in its dialog, with button texts on one line,
    Steam's dialog never grows to scroll, and the bar stays in view however tall they are or wherever focus or a ref
    scrolls them). Host scans of Steam's page (theme colours, the game page's anchor) skip the elements
    inside a mount, which may carry Steam's readable class names (rule 8). Full
    screen goes through the host: `showPopover()` or `requestFullscreen()` on a ref (`ui.ref`, §5.3) shows that
    node's subtree in a host layer covering the window it is in, a mount of its own on a host-set opaque background,
    shown with the Popover API in that window's top layer (the host never calls `Element.requestFullscreen`, §6.4).
    It needs a user activation of the plugin within 2 s, which it consumes; a plugin has one layer. The layer takes
    focus and makes the rest of its window inert. B always closes it and is the host's (so do `hidePopover`,
    `exitFullscreen` and the node leaving the tree); it also closes before a host dialog or a Steam modal opens in
    its window and when Steam's Quick Access or Steam menu opens, so none is ever under it. `layout`'s `layer`
    (§5.2) tells the plugin, and the renderer fires `toggle` and `fullscreenchange` on the node.
    `addGlobalComponent` (drawing over all of Steam; 10 corpus plugins) is a later step with its own consent line.
    `createPortal` throws `ENOTSUP` and the porting report lists it (one corpus plugin; EnhancedGV's, for its
    game-page node, are replaced by the game-page point, §5.6).
11. **Refs, `document` and `window`.** On `elements` instances a ref holds the renderer's record of its node; a ref
    on a component holds the record of the component's node, whose `element` is that record too (focus 15 corpus
    plugins, `scrollIntoView` 8, `scrollTo` 5, `getBoundingClientRect` 4):
    - Records read their tag, attributes, `classList`, `dataset`, `style`, `textContent`, parent and children from
      the tree, and `querySelector`, `querySelectorAll`, `closest`, `matches` and `contains` search it (type, class,
      id and attribute selectors, `:not()` of them, with descendant and child combinators, in lists; another selector
      throws `ENOTSUP`). As §5.6's refs do today, a record is
      `isConnected` while its tree is mounted, has its parent record (the document's `body` at the tree's top) as
      `offsetParent` while its last box is not
      empty, the renderer's `document` as `ownerDocument` (no element focused, the plugin's `window` as
      `defaultView`) and, as a `video`, `readyState` 4 and `networkState` 1. An input's `value` is what its events
      last said, else its `value` attribute.
    - Records change as DOM elements do (attributes, `className`, `classList`, `style`, `textContent`, and children
      appended, inserted or removed, made with `document.createElement`); a change goes out with the next tree as a
      commit's does, and React's next commit of a prop wins over what the record set of that attribute or style
      property, as React DOM's does (21 corpus plugins style elements directly). `addEventListener` and `removeEventListener` add and remove rule 6's handlers as `on…`
      props do.
    - `focus`, `blur`, `scrollIntoView`, `scrollTo`, `scrollBy`, `play`, `pause`, `showPopover`, `hidePopover`,
      `requestFullscreen` and `exitFullscreen` go to the host through `ui.ref` (§5.3), once a `layout` has reported
      the node's box with `ref`, so hostd has a tree that marks it (a call from an effect of the commit that mounted
      it would come before hostd's check of that tree); a node no ref holds (one a search found) is marked `ref: true`
      in the next tree until its calls are answered (while the tree holds rule 3's 100, a search's next mark waits for
      one of them to go, and fails with `EBUSY` if refs alone hold them, or with `EINVAL` if its tree unmounts first),
      and a call it gets `EINVAL` for waits once more, for the box of
      the marked tree (the one before may have come from an older tree's layout). A call fails with `EINVAL` if its
      node leaves the tree first and `ETIMEDOUT` after 5 s without a box; shim-l3 reports again, in a later report,
      the box of a node first drawn with `ref` that a report left out (past its 2,000 nodes).
    - Layout reads (`getBoundingClientRect`, `offset…`, `client…`, `scroll…`) are synchronous and return the box
      from the last `layout` (§5.2), which shim-l3 reports for every node with `ref` and its element children (as
      EnhancedGV's gallery reads `strip.children[i].offsetLeft`; a component's box is its first host node), at most
      2,000 nodes in tree order, on mount, when a node is first drawn with `ref` and whenever a box changes, at most
      10 reports a second, fewer when measuring is slow (rule 15); so a read is usually up to a tenth of a second old, at most about a second, and an empty box before the first. `offsetLeft` and `offsetTop` count from the offset
      parent's content, its scroll included. Setting `scrollLeft` or `scrollTop` is a `scrollTo`. `window.innerWidth`, `innerHeight`
      and the `resize` event follow `layout`'s `view` (1,280 × 800 before the first); `fullscreenchange` reaches
      `document` too, whose `fullscreenElement` is the record of the node the layer shows.
    - `ResizeObserver` and `IntersectionObserver` report from those boxes after a `layout`, an element's first box first,
      so they count among the 100 `ref` nodes like other refs. `IntersectionObserver` compares with the size of its surface's window, or
      its `root`'s box when one was reported, and `rootMargin`; other boxes that clip the element do not count.
      `MutationObserver` never reports: a plugin changes its own tree itself, and Steam's is out of its sight. On §6
      instances none of them report.
    - `document.head` and `document.body` take `style` elements (plugin CSS, §6.9); appending anything else to them
      throws `ENOTSUP` (that is `addGlobalComponent`'s step). `document.createElement`, `createTextNode`,
      `getElementById` and `querySelector(All)` work over the plugin's element trees.
    - Anything else throws `ENOTSUP` (`click()`, `innerHTML` but a `style` element's, which is its text,
      `getComputedStyle`, `execCommand`, a canvas's `getContext`, …), and the porting report counts it. On §6
      instances refs stay as §5.6 says.
12. **Focus and gamepad.** Steam's components join Steam's focus tree, as the points' re-provided contexts already
    allow (§7.3); a plain element is reached only inside a `Focusable` or one of Steam's components, as on Decky.
    Gamepad and focus callbacks are handler ids with rule 6's cut-down payloads. B, Menu, Guide, Quick Access and the
    D-pad directions stay the host's (§6.6), so the props for them are dropped (B on an element-tree modal closes it,
    rule 9), with two mappings for the host
    layer: while it is open, left and right on a focused `Focusable` in it go to that `Focusable`'s
    `onGamepadDirection`, and up and down are consumed, as a host-owned fullscreen gallery's are (§6.6); and when the
    host closes it, the `onCancelButton` of the focused `Focusable` in it, or of the nearest one around that, runs,
    as a `ModalRoot`'s or `ConfirmModal`'s `onEscKeypress` or `onCancel` runs when the host closes the modal (§5.6).
    What the user types in an `input`, `textarea` or `TextField` stays while it has focus, as in a text setting
    (§6.2). A surface's element tree is in a Steam `Focusable` container (B that the tree leaves unused goes to the
    point: back to the Quick Access list, or to Steam), which takes Steam's focus over from a focused placeholder; a
    host dialog of the instance (an `openUrl` sheet, `ui.confirm`, `ui.details`) is drawn over it by the §6 renderer
    (a Quick Access tab's in Steam's main window, §7.3), and Steam's focus moves into it, on the dialog's first
    focus (§5.3), and stays there (the D-pad does not leave it) until it is answered or closed; one over an
    element-tree modal is a sheet, a Steam modal of its own on top of it in the main window (as a Quick Access tab's
    is, §7.3), so nothing of the plugin's covers it, while the modal stays as it is under it; one already open when
    a modal opens moves into a sheet on top of it, which opens before the dialog leaves where it was. While a host
    dialog of the instance is open, its element trees' handlers and links send nothing. `ui.ref`'s `focus` focuses
    its node's own focus stop, else its first.
13. **Guarantees.** hostd's element and CSS checks, `element-components.json` and shim-l3's mounts and layer get an
    adversarial review. Since an element-look plugin can look like Steam where no host bar is
    drawn (a game-page section), catalogue review checks it for imitations of Steam's or Bathysphere's own UI.
    A ref'd image's box tells the plugin the size of an image from its `media.images` hosts: accepted, as those
    hosts already receive what its image URLs carry.
    - No plugin script runs in Steam: shim-l3 makes elements through React from checked props, with no HTML or
      script sink, no `on*` string and no URL that runs code.
    - Nothing from a tree or plugin CSS reaches the network but §6.4's media (re-encoded, or `@steam-media` direct in
      Steam) and links through `ui.openUrl`.
    - A plugin paints only inside its mounts: its panels, sections, pages and slots, its modals and menus, which
      Steam's own managers show under a host bar naming it, and a host layer the user opened, which names it too
      and which B closes.
    - Its CSS styles and matches only elements inside its mounts (§6.9), and it never sees Steam's class names, ids
      or elements.
    - What it draws in a mount stays within rule 15's paint budget, and a mount that holds up a frame is hidden.
    - Only the user's presses count as its user activations, never its own loads, animations or videos.
    - Consent is unchanged: drawing this way needs no permission the plugin does not already hold, whether it is a
      Decky fork or an SDK plugin.
14. **Not covered yet.** Named, so the porting report and the corpus measurement count them:
    - JSX `title`, and a `titleView` in plain elements: the Bathysphere tab's header stays the host's plugin name
      (§7.3). A `titleView` that holds a component (CSS Loader's and TabMaster's buttons) is drawn above the panel;
    - `click()` on refs (6, mostly a `TextField`'s `.element.click()` to raise the keyboard), `innerHTML` assignment
      (7) and `findSP().document` (2) throw `ENOTSUP`;
    - `ReorderableList` (6) and `ColorPickerModal` (3) draw only their children;
    - a toast's JSX icon or logo (about 15) is dropped, since `toasts.show` has none;
    - `addGlobalComponent`, `createPortal`, canvas drawing, audio and iframes (above).

15. **Paint budget.** Some effects cost the browser much per element, however few the nodes, and the checks
    cannot count them: a stylesheet's rules and an element's state decide where they apply. shim-l3 bounds them where
    they are drawn, from the browser's own computed styles. It is a stability guard: the security boundary is the static
    checks, `@scope` and egress. shim-l3 reads, for the mount's elements (and each `::before`, `::after`,
    `::first-line`, `::first-letter` or `::placeholder` one of the plugin's rules gives one, a `::before` or `::after`
    only with a `content`, even one a state rule gives; and a slot drawn inside the mount: only a slot drawn outside
    every mount is a budget of its own), the computed `filter`, `backdrop-filter`,
    `mix-blend-mode`, `transform`, `perspective`, `mask-image`, backgrounds, `box-shadow` and `text-shadow`, the box of
    each, and the dash count of each dashed stroke (`getTotalLength()` over the period of its `stroke-dasharray`). It
    reads them before the mount is shown, counting what an element can reach later too, since an animated effect
    arrives without an event (it still reads `none` at `animationstart`):
    - an element whose `animation-name` names `@keyframes` counts with the largest budgeted effect across all of
      them, and one with a running transition with the values it runs between (the browser's record of it, read
      while it runs: a change the budget sees, such as a class added, is measured at once);
    - rules with user-action and input-state pseudo-classes count as matching: `:hover`, `:active`, `:focus`,
      `:focus-visible`, `:focus-within`, `:checked`, `:indeterminate`, `:placeholder-shown`, `:valid`, `:invalid`,
      `:user-valid`, `:user-invalid`, `:in-range`, `:out-of-range`, `:required`, `:optional`, `:enabled`, `:disabled`,
      `:read-only`, `:read-write`, `:open` and `:closed`;
    - a rule's value that reads custom properties (`var()`, in any case) or the font's size (`em`, `lh` and the like)
      counts on the elements the rule matches, read as each text it may take: every `var()` as it is now, then one
      at a time with each value its custom property takes in the keyframes and state rules that reach the element or
      an ancestor (or, through another `var()`, in any of the plugin's rules), or its fallback; each text read once and
      counted before it is made, computed by the browser on a hidden element in the document's head with the largest
      font size and line height the element reaches (its parent's largest carried down; a relative size computed in a
      parent of that size). A text holding a math function (`calc()`, `pow()`, `sign()` and the like) is computed the
      same way; a plain one is read as written. Past 256 texts for an element, a property with more than 256 values,
      more than 64 `var()`s in one value, or 512 values computed anew in a measure, a value counts as over every
      limit. Container-query units count as the window's larger side (`container-type` is dropped);
    - `inherit`, `unset`, `revert` or `revert-layer` in a state rule or keyframe, or reached through a `var()`, counts
      as the parent's value and every value the plugin's sheets give the property (of those, once a measure, the ones
      reading custom properties and the largest of each kind).

    So that these are the most an effect reaches, the checks clamp an easing's outputs into 0..1 (a `cubic-bezier()`'s
    second and fourth arguments, each `linear()` stop's first: a spring's overshoot is cut) and drop one that is not
    a plain number there, and drop `animation-composition` (which adds an animation's values to the ones under it), a
    value the budget cannot read from a rule (`sibling-index()`, `sibling-count()`, `if()`, `progress()`, `random()`
    and the like) in what it counts, a custom property, a font size or a line height, a font size or line height that a
    math function makes shrink as the parent's grows (a term of the font's size subtracted, or with a negative
    number), and a custom property set to `inherit`, `unset`, `revert` or `revert-layer`; and a rule for a
    pseudo-element the budget does not read (`::marker`, `::selection`, the scrollbar's) drops the declarations it
    would count or could bring: the budgeted properties but `background-color` (a `background` of colours and
    `var()`s is kept as its `background-color`), `animation*`, and a `background` or `mask` with more than a colour.

    It reads them again on every change it can see: a `MutationObserver` on the mount's attributes, classes and
    children and its stylesheets' text, listeners on the media queries the plugin's stylesheets use, a
    `ResizeObserver`, and `animationstart`, `transitionrun`, `pointerdown`, `focusin`, `focusout`, `change` and `input`
    inside the mount (these at most 10 times a second; hover is counted ahead, so the pointer moving reads nothing).
    An element that a `use`, a `pattern` or a `mask` shows again draws none of these effects: shim-l3 sets them to
    `none !important` inline on the original, which the copies take (no corpus plugin draws `use` sprites or patterns).
    Per mount, at most (in brackets, the most any corpus plugin uses, measured in its sources):
    - 4 backdrop filter functions (each function of a `backdrop-filter` list counts) and `mix-blend-mode`s other than
      `normal` (1 at a time: a modal backdrop or a badge, in 10 plugins; `mix-blend-mode` on one element, in 2);
    - 64 blurring functions (`blur()`, `drop-shadow()`) in `filter`s, each of a list counting (one per list item:
      SDH-PlayTime's game cards each hold a `blur(50px)` overlay in its `card.css`, and varta draws a shadow under each
      library tile's badge; six blurs in one list on 64 small elements took over 300 ms a frame);
    - 64 elements with a 3D transform (`perspective`, `translateZ()`, `rotateX()` and the like) or a `mask-image`,
      each drawn on a layer of its own (a few elements each, in 5 and 2 plugins);
    - 256 elements with any other `filter` (Deck-Shelves' `brightness()` on each card, up to 20 a shelf);
    - a blur radius of 64px in any `blur()` or `drop-shadow()` and in a `box-shadow` or `text-shadow` (50px:
      SDH-PlayTime's `card.css`, Junk-Store and MangoPeel's backdrop; shadows to 32px), and 8 shadows in one
      `box-shadow` or `text-shadow` (2);
    - 1,000 dashes in a stroke and 10,000 in the mount (about 40: a `3 3` reference line across a chart in Docky,
      decky-speed-test and steamstatus-decky; decky-translator's progress ring has 1);
    - 128 elements with a `text-shadow` (one per card or row: Deck-Shelves' card labels, up to 20 a shelf, and
      SDH-PlayTime's achievement rows);
    - a painted area of 16 times the mount's: the sum, over its elements, of each box's area inside the mount times its
      layers, where a solid or image background counts 1, a gradient 4 and each text shadow 2 (about 4: a full page
      of panels and cards, each background with at most one gradient, in 97 corpus uses).

    Over a limit, shim-l3 turns the declarations that went over off for that mount (`none` set inline with
    `!important` on those elements, with `transition: none !important`, as a running transition beats `!important`, so
    such an element's other transitions stop too; for a pseudo-element, a `data-bathysphere-off` token on its element
    that a host rule turns into `none !important`, in a cascade layer declared first in the document under a name the
    plugin cannot know, which its `!important` and its own layers cannot beat) and reports each kind as a drop, which
    hostd logs as it logs the checks' (rule 3) (`ui.paint`, §7.1, only for an element-tree target the connection
    shows).

    Two kinds of work shim-l3 does for a plugin wait ten times as long as they last took before they run again:
    writing the plugin's `style` elements of shim-l3's own again (§6.9 rule 5; the browser's recalculation of styles
    and layout counted), per plugin, and measuring the boxes for `ui.layout` (rule 11; the layout it forces counted),
    per surface instance or modal and a second at most, as a slow layout may be Steam's own. A first write, the
    `style` elements of the plugin's trees and the drawing of its trees do not wait: they are the backstop's. An ordinary plugin's 300 rules take 2
    to 16 ms, and 2,000 boxes about as long; 1,000 `:has()` rules over 5,000 elements took 12 s.

    As a backstop, shim-l3 watches a window's frames while one of the plugin's mounts is in it and it is shown (a
    hidden window draws no frames, and the gap across one is no frame): every frame after a draw, and once 60 in a row
    are fast, a probe a second (how late a timer ran, which a long task holds up, and one frame) until one is slow, so
    an idle page draws no frames for it (sampling every frame costs about 30% of a core). 10 frames averaging
    over 60 ms (under 16 a second), or one over 1 s, are tried: the plugin's mounts in that window are hidden
    (`content-visibility: hidden`, their size kept, so nothing moves; the focus given back; trees that come meanwhile
    wait) for 10 frames. If those average more than half as much, the frames are Steam's own, and until 10 frames are
    fast again a trial needs frames twice as slow, so a slow machine does not flicker and a cost on top of it is still
    tried. Else that is a strike against the plugin, and the mounts are shown again: 10 frames averaging (the slowest
    left out, a one-off hitch) over 60 ms and over twice the hidden ones turn the look off at once, and a frame over
    1 s and over twice them is another strike. 3 strikes within 30 s turn it off too. A trial ends when its window is
    hidden. Then every mount of the plugin draws nothing, hostd gives its later instances in Steam §6 trees until hostd
    restarts, logs it in the plugin's log and names it in `health.l3.lookOff`. **Until it is tuned on a device the
    backstop only reports** (with video decoded in software, a fork's autoplaying trailers, and Steam's own hitches as
    game pages open, were taken for the plugin's): it tries nothing and hides nothing; when frames get slow while a plugin's
    mount shows, shim-l3 sends their `slowMs` once a plugin and window and samples that plugin there no more, hostd logs
    it, and every mount draws on (`lookOff` stays empty). Device tuning and the tests turn the trials on with
    `globalThis.__bsBackstop` in Steam's page.
    So a cost that starts late (an
    animation's delay), one that comes back between trials (a stall every few seconds) and spaced spikes are caught,
    while a steady cost under 60 ms a frame is allowed. Steam itself holds up frames (in Big Picture drawn in software, scrolling a
    game page, 6 of 120 frames over 100 ms whether EnhancedGV's section was drawn or hidden), and a one-off cost, such
    as images decoded on a first draw or a stall of Steam's as a game starts, is tried and is nothing; three stalls of
    Steam's within 30 s while a plugin's mount shows count against that plugin. SVG filter primitives
    (`feTurbulence` and the rest) and
    `filter: url(#id)` are not admitted (rules 3 and 5), and markers are dropped. The numbers are software-raster
    measurements (a thousand mount-sized `backdrop-filter`s took 125 s,
    `blur(20px)` on 2,000 elements 18 s, fifty strokes of a million dashes 33 s, a blurred group used 2,000 times
    31.7 s, 10,000 stacked mount-sized radial gradients 51 s, 20 gradient layers on each of 2,000 elements 97 s, eight
    64px text shadows on 2,000 elements 9.9 s, 300 elements animating to `backdrop-filter: blur(20px)` 48.5 s;
    `box-shadow` measured cheap), so they are measured again on a device.

### 6.9 Plugin CSS (Phase D)

A plugin with the element look styles its own elements in Steam with CSS (47 corpus plugins have some: `<style>`
elements in 44, CSS put into the document in 8, imported CSS files in 6; `@keyframes` in 28, `!important` in 30,
pseudo-classes in 20).

1. **Sources.** `style` elements in its element trees; `style` elements it appends to the renderer's
   `document.head` or `document.body` (`document.createElement("style")`); and CSS files its frontend imports, which
   `bathys-plugin build` bundles with their local `@import`s and adds to `document.head` when their module runs
   (§5.6). The renderer sends the `document` ones, the plugin's whole set, with `ui.styles` (§5.3) whenever they
   change; `style` elements travel in their trees.
2. **Checks.** hostd parses every stylesheet with a strict CSS parser, reading its rules as CSS Syntax does (`<!--`
   and `-->` skipped at the top level; in a list of rules a `;` belongs to the next rule's prelude, which it makes
   invalid), and serialises again only what it understood:
   style rules, `@keyframes`, `@media`, `@supports` and `@layer`. Blocks and functions nested more than 32 deep are
   not understood. It drops every other at-rule (`@import`,
   `@font-face`, `@scope`, `@property`, `@container`, `@counter-style`, `@page`, …), an `@media` or `@supports`
   whose condition holds a `url()`, the `::picker()` pseudo-element,
   and declarations as §6.8 rule 7 drops them (a `url()` it does not rewrite, its properties and functions,
   `appearance: base-select`, a typed `attr()`, an `@` outside a string, as in an inline value); no `url(#id)` names an element (rule 3 counts what a reference paints per element, which a rule cannot be). A stylesheet's rules cannot be told apart by subtree as §6.8 rule 5 does, so nothing passes a
   reference on to a clip or mask: those properties take no `var()`, `inherit`, `unset`, `revert` or `revert-layer`, and
   `all` is dropped. `@keyframes`
   and `@layer` names take the plugin's prefix
   (§6.8 rule 4), as do `animation` and `animation-name` in its CSS and inline styles and `#id` selectors, so they
   never meet Steam's; class tokens are mapped as §6.8 rule 8 says. `!important` stays.
3. **Scope.** hostd counts compound selectors as written (a nested rule's together with its parents': an `&`,
   written or implied, counts its parent's), then flattens nested style rules (`&` becomes `:is()` of its parent's
   selector, and a nested selector that begins with a combinator is relative to `&`; declarations after a nested
   rule keep their place, as a rule of their own; once a stylesheet's `&`s have copied 512 KiB of parent selectors,
   rules with `&` are dropped) and writes every
   complex selector, at the top level or inside `:is()`, `:where()`, `:not()` or the `of` of `:nth-child()` and
   `:nth-last-child()`, including those inside `:has()`, to begin with `:scope` and a descendant combinator. It drops a selector that names `:scope`
   or `&` anywhere else, begins with a combinator outside a nested rule, uses a pseudo-class or pseudo-element not on
   bathys-proto's reviewed lists (`ui::css`; none that matches by what is outside the element and its subtree, such
   as `:root`, `:host()`, `:lang()`, `:dir()`, `:visited` or `:target`), has more than 32 compound selectors, or
   nests functional pseudo-classes more than 4 deep (each `&` counting as its `:is()`). A
   relative selector in `:has()` is then anchored inside the mount. hostd wraps each stylesheet in
   `@scope ([data-bs-plugin="<plugin id>"])`, the inner element of each of the plugin's mounts (§6.8 rule 10), and
   puts its prefixed `@keyframes` outside that wrapper, in copies of the `@media`, `@supports` and `@layer` rules
   around them, after an `@layer` statement of the stylesheet's layer names in source order, which keeps the layers'
   order (`@keyframes` and `@layer` statements in a style rule are dropped). Its rules then style and match only elements inside those
   mounts, Steam's components drawn there included, so selectors on Steam's classes under the plugin's own class
   (16 corpus plugins) work, while nothing outside the mounts, Steam's DOM included, can decide whether a rule
   applies. Rules meant for Steam's UI outside them (8 plugins' global selectors on Steam's classes, CSS Loader's
   themes) never apply: theming Steam's UI is `contributes.themes`, still reserved (§3.2). hostd writes no rule head by
   trimming or joining text: each is written token by token, and a declaration it writes must read back as itself, or
   it is dropped. Failing closed, it then reads the whole written stylesheet back with the same tokenizer and refuses
   it unless its top level is exactly `@layer` statements, the prefixed `@keyframes` in their group rules, and one
   `@scope` with the plugin's prelude that ends the input.
4. **Limits.** A stylesheet ≤ 256 KiB; a plugin's CSS (its `ui.styles` set and the `style` elements of its delivered
   trees) ≤ 512 KiB and ≤ 10,000 rules after the checks. `ui.styles` over them fails with `EQUOTA`, more than 2 a
   second with `ERATE`; a tree that would go over draws the error card.
5. **Applying.** hostd pushes the checked set to shim-l3 with `styles {plugin, sheets}` (§7.1, up to 4 MiB; `sheets`
   each checked stylesheet's text, in the set's order) for a plugin of the latest `l3.mounts` while the `elements`
   point is healthy (§5.2), when it changes (an empty set too, as when the sandbox run ends), after each `l3.mounts`
   (a set that is not empty) and when the point becomes healthy (every mounted plugin's set, an empty one too, since
   none went while it was not). shim-l3 puts it,
   as the text of a `style` element of its own, into each
   document that holds one of the plugin's mounts (Steam's main window, the Quick Access menu's) while one is there,
   and a tree's checked `style` element where that element is, both with the class tokens of their class selectors
   mapped (§6.8 rule 8; never inside a string). Each host-media reference (a string `asset:…` or `data-sha256:…`,
   which hostd rewrote a `url()` to) gets its `blob:` URL (`media.get`), `about:invalid` until it arrives (the
   plugin's surfaces are drawn again then, at most once a frame, and its `style` elements of shim-l3's own are written
   again only when they name a reference that arrived); it writes them again at most once every 100 ms, less often when a write is slow (§6.8 rule 15). Inline styles get their references' URLs likewise. §6.8 rule 15's paint budget covers what the plugin's CSS gives its
   elements, in every state.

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
- The `location` and `navigation` of Steam's main window, found through `g_PopupManager` (`GetPopups`,
  `GetName`; route watch for `gamePage.opened` and `gamePage.closed`), or SharedJSContext's own `location`; and
  the global `CLSTAMP` (read only).
Forbidden in L2: hashed class names, class maps, webpack/vite module lookup, React internals (`__reactFiber`, `_owner`, props
patching), `toString()` code matching, DOM queries on Steam's markup. Those belong in `packages/shim-l3` only.

contract.json (`bathysphere.l2-contract/1`) measures stability, not safety. Which methods plugins may call is
decided separately (§7.2).

### 7.1 Shim transport (CDP only)

- Target: hostd injects only into a target with `type` `"page"`, title `SharedJSContext` and a `url` whose
  origin is exactly `https://steamloopback.host`. If no target matches, or more than one does, it injects
  nothing and health reports `cdp: no unique SharedJSContext target`. hostd remembers the target id. Before each
  re-injection it checks the id and origin again, and it drops every `Runtime.bindingCalled` from another
  target, session or execution context.
- hostd is Bathysphere's only CDP client. After the listener check (§4 Shim) it opens the target's debugger
  WebSocket and uses only the `Runtime` domain (`addBinding`, `removeBinding`, `evaluate` of the shim bundles
  only, `callFunctionOn`, `getProperties`, `releaseObject`). There is no TCP listener and no token in Steam's
  page; hostd's TCP listeners reject `Origin: https://steamloopback.host` (§8.1).
- Injection: hostd checks the target and its debugger URL again right before each injection, draws a binding name
  (`b` + 32 random hex) and a nonce (64 random hex), calls `Runtime.addBinding {name}` scoped to the target's main
  world where CDP allows it, then `Runtime.evaluate` of `shim.js` with `returnByValue: false`. `shim.js` is one
  classic-script expression holding the placeholders `__BATHYS_SHIM_BINDING__` and `__BATHYS_SHIM_NONCE__` exactly
  once each; hostd replaces them with the JSON strings of the binding name and nonce and refuses a bundle with any
  other count. The expression evaluates to the shim's handler object (`receive`, `l3port`, `l3State`, `stop`);
  hostd keeps its `objectId`. Neither shim listens on `window`. The shim copies the binding function into its
  closure and deletes the global property; nothing of the shim stays on `window`. On every re-injection hostd calls
  `Runtime.removeBinding` for the previous name. The binding name and nonce do not authenticate the shim against
  other code in SharedJSContext (Decky, other tools' injections): everything the shim sends is untrusted input, and
  hostd accepts only what the rules below allow.
- Shim → host: one JSON object per binding call, ≤ 1 MiB, arriving as `Runtime.bindingCalled`:
  `{nonce, id?, op, p}` (requests) where `op` is a shim op below. hostd drops (and counts in health
  `cdp.dropped`) any payload with a wrong binding name, wrong nonce, another target, session or execution
  context, or invalid JSON. After 100 dropped payloads in 10 s from one context it stops reading
  `Runtime.bindingCalled` from that context until the next injection.
- Host → shim: `Runtime.callFunctionOn {objectId, functionDeclaration: "function(m){this.receive(m)}",
  arguments: [{value: "<json>"}]}` carrying a response `{id, ok, v|e}` or a push `{ev, p}`; ≤ 1 MiB, except
  `surface.tree`, `modal.open` and (Phase D) `styles` pushes and `surface.open` responses ≤ 4 MiB (a delivered tree
  is ≤ 2 MiB, §6.3, and a stylesheet set's JSON at most 6 bytes for each of its 512 KiB, §6.9) and `media.get`
  responses ≤ 8 MiB (control characters stay raw in a declaration's value, which JSON writes in 6 bytes each). A
  `surface.open` whose answer cannot be sent closes the instance it opened, as `surface.close` would. Messages wait
  in one queue per injection, in order, and one plugin can neither end the connection nor fill the queue: (Phase D) a
  plugin's `surface.tree` takes the place of its tree for the same instance or modal still queued, and its `styles`
  of its set still queued, so the newest arrives and the queue holds one of each; what is still queued for an
  instance or modal that closes is dropped, so queued trees are bounded by the instances a connection may show
  (§8.2: 64) and one modal per plugin. A close (`modal.closed`, `route.close`, `dialog.closed`) drops what is queued
  for its modal, page or dialog and takes the place of a close of it still queued; with its open still queued, it
  cancels both, as shim-l3 never saw it. So queued closes are bounded by the targets shim-l3 has, however often a
  plugin closes (`ui.navigate {back}` needs no press), and neither trees nor closes take a place in the queue. The
  pushes a plugin starts (`ref`, `modal.open`, `route.open`, and the `dialog.open` of its `ui.confirm` or
  `ui.details`) take at most 32 places for it, all plugins' together at most 256, and one beyond that is refused
  while the connection stays: the call that started it (`ui.ref`, `ui.modal.open`, `ui.navigate` to a page,
  `ui.confirm`, `ui.details`) fails with `EBUSY` and leaves nothing behind (no modal, no page params, no open sheet
  pausing the plugin's activation clock; an activation it used stays used). The host's own messages (responses, `shim.*` requests, which their in-flight limits bound, and its other
  pushes: the sheets of its own flows, `l3.mounts`, `sideMenus.close`) take the rest of 512 places. A plugin cannot
  fill them, since its trees and closes take no place and what it starts takes its share; should a message about a
  plugin still not fit, it is dropped and logged, and only one about none ends the connection (each of its
  instances closes).
- When the execution context is destroyed or the target reloads, the `objectId` is dead: hostd re-injects with a
  new binding name and nonce (subject to the §4 crash breaker).
- Shim ops: `hello {steamBuild, bundler, contract: {ok, missing: [string], arity: [{method, expected, actual}]}} ->
  {hostVersion, api}` (`arity` ≤ 1,000 entries; a function whose `length` is 0, as CEF's native bindings report, is
  no evidence and never listed; L2 is degraded by a missing or changed method, named in its reason, but not by one
  Steam has only inside browser views, `BrowserView.RegisterForMessageFromParent`), `shim.result {id, ok, v|e}` (answers `shim.call`, `shim.store`, `shim.internal`,
  `shim.register` and `shim.unregister`), `shim.event {name, payload}`, (Phase D) `shim.callback {handles, args}` (a
  Steam callback of the plugin registrations `handles`, §7.2), `l3.health {point, ok, reason?}`, and for the L3 renderer
  `surface.open`, `surface.close`, `ui.event`, `ui.setting`, `link.open`, `menu.run`, `dialog.answer` (shapes as in
  §8.2), `copy.done {plugin} -> {}` (as §8.2, but only for a plugin of the latest `l3.mounts`, else `EPERM`, and at
  most 4 per second per injection), `media.get {plugin, url} -> {mime, data}` (base64 of the re-encoded image) and
  `plugin.instructions {plugin} -> [{id, title, admin, steps: [{text, command?, url?, sha256?, runsCode}]}]` (the
  installed manifest's instructions with hostd's `runsCode` flags), and (Phase D) `ui.layout {plugin, surface, id,
  inst?, view, boxes, layer}` (§6.8: forwarded to the plugin as `layout`, §5.2) and `ui.paint {plugin, surface, id,
  inst?, drops: [{kind, n}], slowMs?} -> {}` (§6.8 rule 15: hostd logs the first drop of each kind per sandbox run, and
  `slowMs` turns the plugin's element look off until hostd restarts, naming it in `health.l3.lookOff`, once the
  backstop enforces (until it is tuned on a device hostd only logs it); `kind` ∈
  `blend`, `blurFilter`, `layer3d`, `filter`, `blurRadius`, `shadows`, `dashesStroke`, `dashesMount`, `textShadow`,
  `area`, `reused`). `point` ∈ `resolver`, `gamePage`,
  `quickAccessTab`, `contextMenu`, `media`, (Phase D) `route`, `elements`.
- Acceptance: shim `surface.open` is accepted only for a (plugin, point, id) in the latest `l3.mounts` push,
  `menu.run` only for a context-menu entry in it, and `media.get` and `plugin.instructions` only for its plugins.
  Shim `ui.event`, `ui.setting`, `link.open`, `surface.close`, `dialog.answer` and `ui.layout` are accepted only for
  surface instances and dialogs of the current injection (`ui.layout` only for element-tree instances and their modals,
  else `EINVAL`). hostd pushes to the shim only the trees, dialogs and modals of
  those instances, with every `textField {secret: true}` `value` replaced by `""`, and (Phase D) its plugins' checked
  CSS (§6.9) and their `ui.ref` actions (§6.8).
- `media.get`: `url` is a remote URL (not `@steam-media`) in a tree delivered to the shim, `asset:<path>` (a
  png, jpg or webp under the plugin's `assets/`, ≤ 10 MiB) or `data-sha256:<64 hex>` (§6.4). hostd answers only
  with the media worker's re-encoded copy.
- Host pushes: `shim.call {id, method, args}`, `shim.store {id, store, path}`, `shim.internal {id, op, appid,
  text?}` (§7.2 host-internal list: `launchOptions.get {appid} -> {text}`, from the first app-details callback,
  unregistered after it or after 2 s, `launchOptions.set {appid, text} -> {}`, `app.name {appid} -> {name}`, `""` for an app Steam does not know,
  `library.read {appid} -> {games, tagNames, next?}`, the `steam.apps.library` page of the games from `appid` on, read
  from `appStore`'s `allApps` (`app_type` 1; `reviewPct` only when `review_score_with_bombs` is not 0), its tag names
  and covers, and `collectionStore`'s hidden collection, and
  `app.artworkChanged {appid, text?} -> {}`, after which Steam loads the app's custom images again; any other `op` → `EINVAL`),
  (Phase D) `shim.register {id, handle, method, args} -> {}` and `shim.unregister {id, handle} -> {}` (§7.2),
  `surface.tree`, `l3.mounts {points: [{plugin, pluginName, point, id, title, icon?}]}` (`point` `gamePage`,
  `quickAccessTab`, `contextMenu` or (Phase D) `route`; `icon` an `asset:` path the shim fetches with `media.get`,
  for a route the plugin's icon), `dialog.open`, `dialog.closed`, `modal.open`, `modal.closed`, (Phase D)
  `route.open {plugin, id}` (§5.6: open that mounted route in Steam's main window, §7.3), `route.close {plugin, id}`
  (§5.6: go back from that page if Steam's main window shows it), `sideMenus.close {}` (§5.6: close Steam's side
  menus, §7.3), `styles {plugin, sheets}` (§6.9) and `ref {plugin, surface, id, inst?, key, op, args?, noActivation?}`
  (§5.3 `ui.ref`; `noActivation: true` on a `focus` that came without a user activation), and to `shim-store.js` only
  `store.sections {appid, sections}` (§7.4).
- Loading shim-l3: once per injection, in its own task, once L3 is on and the shim's `hello` names the build
  hostd read. hostd evaluates `shim-l3.js` (`returnByValue: false`) to its start function and calls
  `start(this.l3port(), boot)` on the shim's handler (`Runtime.callFunctionOn`, `returnByValue: true`), with
  `boot = {clstamp, bundler, pack: [every applying anchor pack, developer packs first, highest version
  first]}` (§7.3). `start` answers `{status, pack}`: `status` is `bathysphere shim-l3 <version>: started` or
  `inert: <why>` (`inert: no port` when the shim already handed out its port in this injection), `pack` the
  index in `boot.pack` of the pack shim-l3 validated and took, or `null`. The call has a 5 s timeout. If it
  times out, hostd asks the shim's `l3State()` every 2 s for up to 30 s: `attached` means the start ran,
  `stopped` fails the load, and still `none` makes hostd load shim-l3 once more. Health `l3.dataPack`
  (`<id>@<version>`) and `packSource` name the pack shim-l3 took; only after a start that timed out but ran
  does hostd name the pack the envelopes select.
- Steam build: hostd reads the CLSTAMP from Steam's on-disk `steamui/` files with the extractor compat-ci uses
  (§7.3) and uses `hello.steamBuild` (a string) only as a cross-check; on mismatch L3 is `unavailable` ("build
  mismatch").
- `shim.event` names: `app.started`, `app.stopped`, `gamePage.opened` (from the main window's route) become host
  events (§5.2), an `app.started` only for an app missing from hostd's running set (never appid 0 or Home);
  `steam.suspend` and `steam.resume` (health, re-injection) and `gamePage.closed {appid}` are host-internal and
  never reach plugins. The route watch sends `gamePage.closed` once when the main window's route leaves
  `/library/app/<appid>`, before the `gamePage.opened` of the next game page; hostd then ends that page's focus
  (§5.2 ctx falls back to the running game) and open instances re-render (250 ms debounce).

### 7.2 Plugin-callable allowlist

- `steam.call` and `steam.store.get` accept only entries of `crates/bathys-steam/plugin-callable.json`
  (`{"schema": "bathysphere.plugin-callable/1", "methods": {"<Ns.Method>": {"reason", "since", "permission", "kind",
  "plugins", "args"?}}, "stores": {"<store>": {"<member path>": {"reason", "since", "permission", "kind",
  "plugins"}}}}`). `permission` is the narrowest
  §3.3 permission whose data the entry returns (`steam.apps.read` for Steam's own data, `system.info` for the
  device's); a call needs `steam.shim` and that permission. hostd enforces the list and each entry's permission (the
  file is compiled into hostd); the shim bundle embeds a byte-for-byte copy (`packages/shim/src/plugin-callable.json`, kept equal by a test) only as a
  second check. Every tool reads hostd's file, directly or as `pluginCallable` in
  `schemas/gen/proto-tables.json` (tools/review, the codemod, the wasm validator); no other copy exists. v1.1
  shipped the list empty; host API 1.2.0 ships the entries below. The list is curated by the host, reviewed by a
  maintainer, and separate from the stability contract generated by compat-ci. A method must be both in the
  contract and on this list.
- Every entry's `kind` is what its name says: `read` (the name after the namespace matches
  `^(Get|Is|Has|BIs|BHas|BCan)[A-Z]`; every store member is one), `register` (it starts with `Register`) or `write`
  (any other name). Every method has a known arity in the contract. `plugins` names, as Decky's plugin database
  does, the 1 to 128 Decky plugins the entry unblocks (each `^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$`, unique).
  A write's and a registration's `args` hold one rule for each argument: a write's for each of its most
  arguments in the contract, a registration's for each before its callback, the last; a read has none. A rule is
  `{"type"}` (`integer`, `number`, `string`, `boolean` or `appid`) with exactly one value rule, none for a boolean
  or an `appid`: `enum` (1 to 64 unique values of the type), `min` and `max` (numbers of the type, `min` ≤ `max`)
  or `pattern` (a §3.2 `values` pattern, matched whole). bathys-proto refuses a list that breaks any of these, with
  the never-list. An `appid` is an integer from 1 to 4294967295 that hostd also looks up before the call reaches the
  shim: an installed app or a non-Steam shortcut of this device, never Home or one of Bathysphere's own shortcuts
  (§8.3; else `ENOENT`), as the typed per-app methods of §5.3 do.
- The entries of host API 1.2.0, chosen from the corpus (§10.2) by how many plugins call them, are the reads
  `InstallFolder.GetInstallFolders` and `Settings.GetCurrentLanguage`, the write
  `Apps.SetAppResolutionOverride(appid, "Default" | "Native" | "<w>x<h>")` (3 or 4 digits a side), and the
  registrations
  `Apps.RegisterForGameActionStart`, `Apps.RegisterForGameActionEnd`, `Downloads.RegisterForDownloadItems`,
  `GameSessions.RegisterForAppLifetimeNotifications`, `User.RegisterForPrepareForSystemSuspendProgress`,
  `User.RegisterForResumeSuspendedGamesProgress` and `User.RegisterForShutdownStart`, each with no argument but
  its callback. The three `User.*` registrations, which tell when the device sleeps, wakes or Steam shuts down, have
  `permission` `system.info` (its consent words cover the device's power, §4.1); the other seven `steam.apps.read`.
- Never on it: `Console.*`, `Auth.*`, writes in `User.*`, `User.GetLoginUsers`, `Messaging.*`, `WebChat.*`,
  `Browser.OpenDevTools`, `URL.ExecuteSteamURL`, System power, format, reboot and OS-branch methods, writes in
  `Updates.*`, `Parental.*`, writes in `FamilySharing.*`, writes in `InstallFolder.*`, `Apps.AddShortcut`,
  `Apps.RemoveShortcut` and `Apps.SetShortcut*`, `Apps.SetAppLaunchOptions`, `Apps.GetLaunchOptionsForApp`,
  `Apps.CreateDesktopShortcutForApp`, `Apps.InstallFlatpakAppAndCreateShortcut`, `Apps.SetCustomLogoPositionForApp`,
  `Apps.ClearCustomLogoPositionForApp`, writes in `Downloads.*`,
  `RemotePlay.Install*`, writes in `Settings.*`, any method or member that returns data a §3.3 permission gates
  beyond its entry's `permission` (launch options, shortcut fields, login users), and any method or store member
  whose name contains, ASCII case-insensitively, `Secret`, `Token`, `Password`, `Credential`, `SteamGuard`,
  `Cookie`, `AuthSession`, `AccountName`, `Login`, `Email`, `Phone`, `Wallet`, `Payment`, `Purchase` or
  `Machine`. `stores` never lists `securitystore`. These names are also matched against every `steam.store.get`
  path segment and every key met while serialising (§5.3). Phase D adds: any method that starts, stops or
  installs a program or game (other than the reviewable writes below), opens a URL, protocol or local path,
  injects input, or changes network, proxy, Wi-Fi or Bluetooth settings; any method that invites, messages or
  grants another user anything, publishes, uploads or deletes anything, or resolves cloud saves; any that shows
  Steam-styled UI with plugin text or passes bytes, markup, URLs or paths that Steam parses; and any registration
  that reports input, keyboard or text entry: by name, a `Register*` method in `Input.*` or whose name contains,
  ASCII case-insensitively, `Input`, `Keyboard`, `Mouse`, `Touch` or `Text`.
- Adding an entry (Phase D): a host change in this repository, one function or store member at a
  time, with the Decky plugins that use it (from the corpus, §10.2) and those it unblocks (rule 12). A maintainer
  reviews every entry. A write's `reason` names the change in plain words, as the consent line
  shows it (§4.1 `steam.writes`). `permission` is a §3.3 permission whose consent words cover what the entry reads
  or name the change it makes, or one the same change adds to §3.3. A write runs only if the manifest's
  `steamWrites` lists it, and only from a user action of the plugin (an activation, §5.3) or while a surface of the
  plugin is open, unless that `steamWrites` entry has `background: true` (else `EPERM`). A plugin whose last
  consent was asked by a host before 1.2.0 (no `consentedApi` in `state.json`, §2) gets writes and registrations
  only after new consent: `EPERM` until an update or reinstall asks again. Entries ship with hostd, so a plugin that
  needs one declares an `api` range of that release; on a Steam build whose contract lacks it the call is
  `ENOTSUP`, and compat-ci reports the build.
- Registrations (Phase D): `steam.call` of a `register` entry gives the calling run a new handle (an integer, never
  reused while hostd runs; at most 64 live per plugin, else `EQUOTA`) and pushes `shim.register {id, handle, method,
  args}` (§7.1); when that request fails (a timeout, a lost reply), the handle ends and hostd pushes
  `shim.unregister` in case the shim registered it. The shim registers a method once per injection and arguments, shared with a host-internal
  registration of it, and keeps every handle that shares it; Steam may call back inside the registering call. Each
  callback goes to hostd once as `shim.callback {handles, args}`, the arguments serialised as `steam.store.get`
  results (§5.3; at most 10 a second per registration, so a busy one costs Steam little; the rest wait in order, at
  most 32, the oldest dropped first, and go to the handles still there). hostd sends it, its keys checked against the
  never-list again and dropped when they hold the app id of Home or of one of Bathysphere's own shortcuts, as a
  number or a decimal string (a 64-bit game id by its upper half; §8.3), as the invoke `steam.callback {method,
  handle, args}` to the run of each handle, at most 10 per
  second per plugin; the rest wait in order, at most 32 per plugin, the oldest dropped first, and a handle's go with
  it (`steam.unregister`, the end of its run). A callback reaches a run only while it is ready (§4: waiting ones
  never start or keep a sandbox). A callback can reach the plugin before the `steam.call` that registered
  returns; the plugin matches it by `handle`. `steam.unregister {handle}` ends one; the end of a run (a stop, a
  crash, a disable, an uninstall) ends all of that run's, and hostd pushes `shim.unregister {id, handle}` for each
  so the shim unregisters from Steam what no one shares any more. A new injection registers every live handle
  again. The Decky stand-ins return Steam's `{unregister()}` at once and call the callback (§5.6); they answer
  Steam's older `System.RegisterForOnSuspendRequest` and `System.RegisterForOnResumeFromSuspend`, which are not in the
  L2 contract and stay off this list, through the suspend and resume entries.
- The never-list stays in Phase D, except that these may be reviewed out one function at a time, each shown in
  consent through `steamWrites` (§4): writes in `Downloads.*` and `InstallFolder.*`, System suspend, and writes in
  `Settings.*` other than account and security settings. Writes in `Updates.*` and `FamilySharing.*` stay never, as
  do launch options, shortcuts and `URL.ExecuteSteamURL`, because they start code outside the sandbox (only the
  typed broker methods of §5.3 write launch options), and accounts and credentials. Other writes a plugin needs may
  also become typed broker methods (§5.3).
- Host-internal: `packages/shim/src/host-internal.json` lists every contract method and store member the shim
  uses for hostd; plugins cannot name them unless a reviewed entry also lists one (Phase D: only a registration,
  which the shim then shares). In v1.1:
  `Apps.SetAppLaunchOptions` (`steam.apps.launchOptions.set`),
  `Apps.SetCustomLogoPositionForApp` and `Apps.ClearCustomLogoPositionForApp` (after artwork changed, the app's custom
  logo position written as it is, or none: Steam then looks at its images again; the shim writes nothing else to Steam),
  `Apps.RegisterForAppDetails` (launch-options read from `strLaunchOptions`; unregistered
  after the first callback or 2 s), `GameSessions.RegisterForAppLifetimeNotifications` (`app.started`,
  `app.stopped`, the running app), `User.RegisterForPrepareForSystemSuspendProgress` and
  `User.RegisterForResumeSuspendedGamesProgress` (`steam.suspend`, `steam.resume`),
  `SteamUIStore.MainRunningAppID` (fallback `SteamUIStore.m_runningAppIDs`) for the running app,
  `appStore.GetAppOverviewByAppID` (an app's `display_name`, for the ctx of a game never installed here),
  `g_PopupManager.GetPopups` and `GetName` with the main window's `location` and `navigation` (route watch,
  `gamePage.opened`, `gamePage.closed`), and the globals `CLSTAMP`, `location` and `navigation`. The list
  equals bathys-proto's (a test compares them). compat-ci's shim lint takes both lists (`--host-internal
  packages/shim/src/host-internal.json --plugin-callable crates/bathys-steam/plugin-callable.json`) and fails
  on any contract method key, `SteamClient.Ns.Method` name or core store used in an L2 file of
  `packages/shim` that is on neither (`unlisted-method`, `unlisted-store`); the generated contract module is
  exempt only while it is byte-equal to `emit-ts` output. Other
  Steam reads are L0 (§5.3), and `ui.openUrl` in Steam uses `steam://openurl/` at L0, not the shim.

### 7.3 L3 points (quarantined, health-gated)

- `shim-l3.js` is injected separately, only while `layers.l3` is on and an anchor pack applies to the running
  build.
  It adds the Quick Access tab, the game-page section (both in goal 1), library context-menu entries,
  (Phase D) routes and the home suggestion. Each
  point self-tests, reports `l3.health {point, ok, reason}`, and mounts only after its self-test passes; a
  failing point unmounts itself, its surfaces fall back to L1, and the host shows "paused on this Steam build".
  Theme tokens are not an L3 point in v1.1 (§3.2), and they colour only §6 trees. A plugin's own CSS styles only its
  element trees' mounts (§6.9), and no plugin is handed Steam's class names.
- Anchor packs: shim-l3 finds Steam's UI code through JSON documents of schema `bathysphere.l3-anchors/1`
  (`packages/shim-l3/anchors/README.md` and `schema.json`); shim-l3 and compat-ci enforce the same rules, every
  pattern matching the whole string, in ASCII. A release ships one pack per bundler era in
  `$prefix/share/bathysphere/l3/`, `steamui-webpack.json` and `steamui-vite.json` (copied from
  `packages/shim-l3/anchors/webpack.json` and `vite.json`; the release check requires both, each the pack
  `steamui-<era>` for its bundler, and refuses a `shim-l3.js` that still carries placeholders). While
  `developerMode` is on, hostd also reads packs from `data/l3/`; `bathys l3 add <file>` adds one there, only
  while `developerMode` is on (hostd's setting when hostd runs, else `state.json`; otherwise exit 4), after the
  envelope checks below, copying it atomically to `data/l3/<id>.json` (replacing a pack of the same id). In each
  directory hostd reads at most 256 regular files named `*.json` (hidden files and symlinks skipped), each at
  most 1 MiB, and checks only the envelope: `schema`; `id` matching `^[a-z0-9][a-z0-9.-]{0,63}$`; an integer
  `version` from 1 to 2^31; and `appliesTo`, an object with `bundler` (`webpack` or `vite`) and optional
  inclusive `minClstamp` and `maxClstamp` (digit strings, `minClstamp` not above `maxClstamp`). A file that fails
  is skipped and logged. hostd passes every pack that applies to the running client (the bundler from the
  shim's `hello`, the CLSTAMP read from Steam's `steamui/` files) to shim-l3 as the boot field `pack` (§7.1):
  developer packs first, then shipped packs, each group highest `version` first, at most 16. shim-l3 validates
  each pack fully, ignores those that fail, and uses the highest `version` of one pack id, the first on a tie,
  so a developer pack of the same id and version replaces the shipped one; packs of more than one id make the
  resolver fail. The pack is chosen at that load and kept for the injection. Each point needs the lookups in
  `points.<point>.lookups`; a pack without them pauses that point only. With no applying pack, L3 is
  unavailable with the reason `no anchor pack for <bundler> build <clstamp>`. Health `l3.dataPack` is
  `<id>@<version>` of the pack shim-l3 uses and `l3.packSource` is `release` or `developer`. A `type: class`
  export lookup matches a constructor that declares every listed member itself, as an own static or an own
  member of its prototype (a subclass that only inherits them is another class: Steam's TextField module
  exports one next to TextField); a live instance may inherit them. On Vite builds `reach: module` means the
  value is exported by a loaded chunk, or is the module an exported CommonJS wrapper returns (React, react-dom,
  react-dom/client); hostd reads no chunk's module scope, so a value held only there needs `reach: live` and is
  met in the live page (the Vite pack does this for the Quick Access renderers `qam.browserView` and
  `qam.embedded`). The live page is the one React root that draws every Steam window (`#root` in
  SharedJSContext, through portals), which shim-l3 finds by climbing from the React nodes of Steam's main
  window (from `g_PopupManager.GetPopups`: an array, a Map or an iterator). A required `reach: module` lookup
  shim-l3 can match only in the live page is still used, and
  the resolver reports degraded (`<id> is matched in the live page`).
- Game-page slot: one host container before the visible page anchor, with one sub-slot per plugin and a
  per-sub-slot error boundary, rendered in its own React root (react-dom/client `createRoot`, the pack lookup
  `core.reactDomClient`: an export object with `createRoot` and without `createPortal`) on a host-owned
  element, never through a portal; a pack without that lookup pauses the gamePage point only. A placeholder
  focus stop is drawn before the sandbox answers. The appid from the
  fiber must equal the route appid. No router or render patching, and no DOM mutation during Steam's render. The
  slot reattaches after a page rebuild within a 2 s grace and replays early presses within 2.5 s.
  `gamePage.opened` is emitted from the route. When content replaces a focused placeholder, focus moves to the
  first real stop in the next frame.
- Self-tests: resolver (pack present; every lookup a point needs resolves to a function or class; `GamepadButton`
  values and `vgp_*` names match the contract), exactly one anchor within 3 s on a `/library/app/<id>` route,
  appid match, nav-node capture (the captured node is an ancestor of the slot and, after mount, has a child
  inside the slot), `elementFromPoint` at the centre of the slot's visible part (its box clipped by the window
  less Steam's top bar and footer, and by the ancestors that clip it, such as the page's scroll container) hits the slot and does not cover
  Play, by 3 s after the slot was (re)mounted (Steam fades a page in under the one it leaves; a failure names
  the element hit); more than 3 failed reattaches in 30 s pauses the point; an error boundary trip pauses only that
  plugin's sub-slot.
- Home suggestion (`steam.home`, §5.3): the `homeSuggestion` mount's game first in the recent-games row of Steam's
  home screen, with its line as that card's label, under the card in Steam's blue. The row is the live component
  lookup `home.recentGames`, met in the main window while its path is `/library/home`; the wrapped component above it
  (a memo or MobX observer object whose `type` is a function) is wrapped so that each of its draws hands the row it
  returns to the host's component, which puts the game first in the row's `games` and gives Steam's carousel an
  `fnGetLabel` for it (after the running game and its separator, when the row starts with them). Steam draws the card
  itself (its art, Play or Install). The wrapped component is the first such object within 8 fibers above the row,
  and the section on screen draws with the wrapper too; a later suggestion draws the row again at once. An error while
  the host's part draws, or 3 draws of the wrapped component without the row, show Steam's row as Steam made it and
  pause the point, which puts the original component back only where the host's wrapper is still in place (another
  loader's later one stays); the next injection unwraps the host's own. Home without the row is looked at at most 20
  times an injection.
- Routes (Phase D): a `contributes.routes` entry is a full page in Steam's main window at
  `/bathysphere/<plugin id>/<id>`, which the plugin opens with `Navigation.Navigate(<path>)` (§5.6). On
  `route.open {plugin, id}` shim-l3 pushes that path on react-router's history, found in the contexts above Steam's
  top-level route switch (`route.switch`, a live component lookup: it draws the first matching route's page in a
  container element, and nothing for a path it does not know): Steam navigates as it does to its own pages. While
  the location is that path, shim-l3 draws the page from timers and the history listener, never inside Steam's
  render: a host-owned element in the switch's container, between Steam's top bar and its footer as Steam's web
  views and dialogs are (the heights Steam sets as `--basicui-header-height` and `--gamepadui-current-footer-height`; else the
  whole container), with its own React root (`core.reactDomClient`) and
  every context above the container re-provided, so its Focusables join Steam's focus tree there; no router or
  render patching, no portal. A bar the host draws outside the plugin's tree carries the plugin's icon, its name
  and "Bathysphere plugin"; the plugin's tree (surface `route`) fills the rest, clipped below the bar, so the plugin
  can neither cover nor style it; an element tree there is at least as tall as that space, so a percentage height
  fills it, and one whose content is taller scrolls. Focus moves into the page when it opens; B, when the tree
  does not use it, is left to Steam, whose root goes back, as from its own pages, and the page closes with its location;
  `route.close {plugin, id}` (§7.1, the plugin's `Navigation.NavigateBack`, §5.6) goes back the same way while the
  location is that page's path. Steam's side menus (the main menu and Quick Access) close when a page opens and on
  `sideMenus.close` (the plugin's `Navigation.CloseSideMenus`), through one reviewed Steam internal: the
  `CloseSideMenus` method of `window.SteamUIStore`, used only once that live value has the shape of the pack's
  `route.sideMenus` (a live class lookup: `CloseSideMenus` and `OpenPowerMenu`, which stable and beta clients
  have). The point needs the lookups in `points.route.lookups` (a pack without the
  point pauses it); self-tests: `SteamUIStore` matching `route.sideMenus` at start, one switch with a container
  element and a router history above it when a page opens, and within 3 s of the page's path the nav-node capture
  (as the game-page slot's) and `elementFromPoint` at the centre of the bar hitting the bar. A failure goes back
  from the open page and pauses the point, which then ignores `route.open` and `sideMenus.close`; while paused,
  and on L1, the page opens in Home (§8.3). A fork's
  game-page content is a section like any other plugin's, drawn in its sub-slot (`gamePageSections`, §5.6).
- The Quick Access tab uses one chain-safe wrapper around the menu renderer (`qam.browserView` or `qam.embedded`)
  that calls whatever else is installed and, while any `quickAccessTabs` contribution is enabled, adds one
  Bathysphere tab (Phase D; v1.1 added one tab per contribution), and restores the original on unmount. When
  another loader's wrapper replaced the renderer's type first, hiding its markers, shim-l3 finds the renderer from
  the menu's tab panels (`qam.tabPanel`): up past the body's own fiber, the one whose props hold
  `onFocusNavDeactivated` whatever function another loader gives it, the nearest memo (below the body are memos of
  Steam's own: one per tab, and the modal manager's root, which other windows use too). It wraps that memo's type,
  whatever it is, so its wrapper is the outermost and both loaders' tabs show; the body's element, which may then
  carry that loader's stand-in, is the one with the body's props. The wrapper acts only while it is the renderer's
  type: wrapped by another loader, it leaves the render as it is, so that loader meets the body as Steam made it.
  The renderer
  draws the menu body (`qam.tabsHost`) through a portal into the menu's own view, and the body builds the tab list
  itself: in the renderer's output the body's element gets a stand-in, the same function every render, that renders
  the body and adds the tab to the list it hands to its parts (the first element whose `tabs` is an array), or takes
  it out when no contribution is enabled or the point stopped. The body picks its tab from the list before the
  stand-in adds ours, so when the list changed the stand-in renders once more. Steam draws the body again when the
  menu opens without drawing the renderer, so after a new injection (hostd restarted) the body may still be drawn
  through the stopped one's stand-in: the new injection gives such a body fiber its own stand-in for the same body
  (stand-ins never wrap stand-ins), matches the body through one, and replaces a tab the stopped one left in the
  list Steam keeps. The renderers are looked for every
  250 ms for 10 s, then every 2 s, for 3 minutes after injection, since Steam mounts the menu only once its main
  window is up; the point fails when neither way finds one. Then, for the rest of the injection, every 2 s it reads
  each wrapped renderer's type and, when that is no longer its newest wrapper (another loader replaced or wrapped
  it; Decky reloads its frontend at runtime), wraps it again on top, never over one of its own wrappers, and moves
  the menu's fibers to the new wrapper; more than 10 times in a minute pauses the point ("another loader replaced
  the Quick Access menu renderer more than 10 times in a minute"). The point reports ok once the menu, through its
  outermost wrapper, has drawn the list with the tab in it, with the detail `found from its tab panels: another
  loader's wrapper hides its marker` or `wrapped again over another loader's wrapper` when so; after it wraps
  again, the reason says the tab is back at the menu's next render. A plugin's tree in the tab is drawn in the menu's document. The tab's title,
  "Bathysphere", and its icon are the host's; the title is in Steam's Quick Access title class
  (`classes.quickAccessMenuClasses` `Title`, as Steam's own tabs give theirs; without it, a host style of the same
  size). Its panel lists every enabled contribution by its plugin's icon and
  name (`<name>: <title>` for a plugin with several), each one of Steam's own buttons (`renderer.dialogButton`), as
  Decky's tab does; A on one shows its tree there, the title then a back control (as B) and the plugin's icon and
  name, in the renderer's own root, the same tree as on L1, and moves focus into it; B that the tree leaves
  unused goes back to the list, with focus on that plugin. Its text fields are Steam's TextField so the on-screen
  keyboard works. A plugin's tab is open while Steam's Quick Access menu is shown with the Bathysphere tab selected
  and that plugin chosen: shim-l3 sends `surface.close` when the menu hides (after the waits below), another tab is
  selected or B goes back to the list, and `surface.open` when the tab is shown again with the plugin still chosen.
  A host dialog of the tab (§5.3: an `openUrl` sheet, `ui.confirm`, `ui.details`) is drawn outside the menu, which
  can hide or close under it (Decky plugins close Steam's side menus and then open a link,
  `Navigation.CloseSideMenus(); Navigation.NavigateToExternalWeb(url)`, SteamGridDB's social buttons among them): as
  a sheet, a §6 renderer of its own drawing it whole as the content of a Steam modal in the main window
  (`renderer.modalRoot` through `renderer.showModal`, as the TextField is; only without them is it drawn in the
  menu), at most three quarters of the screen tall (a taller one scrolls in itself). A sheet stays on top of an
  element-tree modal of the tab that opens (§6.8 rule 12). Steam's own close of a sheet (B, Escape, a tap outside)
  answers the dialog as its Cancel, and so does Steam taking the sheet down any other way. From when a sheet opens
  until it closes the tab's view is hidden, takes no focus and no press in it reaches the plugin, even with the menu
  shown. Steam hides the menu when one of the tab's element-tree modals or menus (drawn in its main window, §6.8
  rule 1) or a sheet opens, and the menu may also close (by the user, or `sideMenus.close`). While it is hidden the
  tab's instance stays open, its view hidden and taking no focus, as long as such a modal, menu or sheet is open,
  and for 3 s after the menu hid or the last of them closed, so that a dialog which a press in the tab or its modal
  leads to still finds it (a press counts for 2 s, §5.3; the third second covers the messages between; Steam shows
  the menu again about 100 ms after a modal closes). It closes once none of these holds; when the menu is shown
  again first, with the plugin still chosen, the panel resumes as it was, and with another tab or plugin chosen the
  instance closes. Shown again after it was away while a sheet was open (a plain close and reopen of the menu is
  left to Steam, as its own tabs are), where Steam left its focus outside the panel (it gives the focus of a stack
  of modals back to the menu's tabs), the panel gets back the element Steam's focus last had in it, or its first
  focus stop once that is gone. The point's self-test is as before.
- The L3 renderer draws §6 nodes with Steam's components, host-owned galleries and video included (§6.4),
  gives every stop a centring scroll handler, and maps `actions` and `actionLabel` to Steam's button handlers
  and legends. A `textField` with `secret: true` is not drawn on L3: the renderer draws the host line "Enter this
  in Bathysphere Home" instead, and hostd never sends a secret field's `value` to the shim. Delivered `setting`
  nodes are drawn as their controls (a text setting opens Steam's TextField like a `textField`), and a change is
  sent with `ui.setting`; a `setting` with `homeOnly`, or one without `control`, is drawn as "Change this in
  Bathysphere Home". A `code` node's Copy button is drawn only after a device run has shown that writing the
  clipboard works in SharedJSContext; until then shim-l3 draws `code` without it. Plugin names and icons on
  dialogs, modals and tabs come from `pluginName` and `media.get`. A `dialog.open` for a plugin with no open,
  unpaused surface on that connection is answered at once as its Cancel (`false`, `null` for details), so hostd
  finishes it and the plugin's activation clock runs again; a surface instance that closes or pauses with a host
  dialog open answers it so too, before its `surface.close`.
- Element trees (Phase D, §6.8, §6.9): shim-l3 draws them in the same slots, tab and pages, each mount as §6.8 rule
  10 says, a modal through Steam's modal manager (`renderer.showModal`) and a `Menu` through Steam's context menu,
  each content and each slot a mount of its own, and every modal, menu and layer under a host bar naming the plugin.
  The optional pack point `elements` holds the lookups they need: `component.<name>` (its name with a lowercase first
  letter) for each of §6.8 rule 9's Steam components (the `renderer.*` ones serve where they match: `Focusable`,
  `DialogButton`, which is Steam's secondary button, `ModalRoot`, `TextField`) and `classes.<map>` for each class map of
  rule 8, a `cssClass` `classMap` lookup without `key`, which yields the whole map (`key` is optional on a `classMap`
  lookup whose id starts with `classes.`, in the anchor schema and compat-ci's checks; maps with the same entries are
  one, and several distinct ones merge into one whose keys hold each map's value, in the order of their sorted
  entries, at runtime as in compat-ci, so it resolves). Unlike other points', a lookup of it that does not resolve
  pauses nothing (anchors/README.md): that component draws as a `div` with its children, that map's tokens stay as
  written, and `l3.health {point: "elements", ok: true, reason}` names them. A pack leaves out a lookup its era cannot
  resolve: a Vite build has no class map objects (its CSS-module classes are constants), and holds `Marquee`, the
  progress bars and the spinners in module scope or with constants for their classes. `ModalPosition` and
  `SimpleModal` have no lookup (a modal of either is drawn in `ModalRoot`). `Tabs`, whose code a MobX observer hides, is the
  one memo its module exports (webpack builds only: a Vite chunk exports many); shim-l3 marks its titles as translated,
  as Steam would look them up otherwise, and draws it as a `div` when it has no tab. Its self-test runs at start in a
  hidden test mount in Steam's main window (else SharedJSContext's document): a scoped rule applies inside it and not
  beside it, a `position: fixed` child's box stays inside it, and the Popover API and `inert` are there. A pack
  without the point, or a failed self-test, pauses it: hostd then sends `render` without `format` to the plugins for
  shim-l3's instances, shim-l3 closes its element-tree instances and opens them again, and those plugins are drawn from
  §6 trees in Steam. Until the point reports ok in an injection it counts as paused; a pack without the point reports
  nothing, as nothing of the build pauses it; health names it `element look` once its self-test failed, and its pause
  pauses no other point. The shipped packs hold the point since rule 15's paint budget exists (its frame backstop
  only reports until it is tuned on a device), and a developer pack's counts as a shipped one's.

### 7.4 Store-page sections (L3, Phase D)

A game's page in Steam's store is Valve's website (`https://store.steampowered.com/app/<appid>/…`) in a page of its
own, signed in as the user; Steam's own UI cannot draw over it. While `layers.l3` is on, hostd draws the
`storePageSections` of enabled plugins inside that page, as §6 trees or, for a plugin with the element look, its
element trees and checked CSS drawn display only (no plugin code), where the page's own scripts can neither read nor
change them:
- Target: a CDP target of `type` `page` whose URL has the origin exactly `https://store.steampowered.com` and the path
  `/app/<appid>`, then nothing, `/`, `?` or `#` (`appid` 1 to 10 digits, not 0); exactly one such target, else none.
  The app is the one in the URL of the main frame hostd injects into, read again right before the injection (the page can
  change its own URL with `history.pushState`, so a section may be told another app than the page shows). A target
  that now shows another app, or none, ends the injection; the next check (§4: every 2 s) injects again.
- Injection, on the same checked DevTools listener as §7.1: `Page.getFrameTree`, `Page.createIsolatedWorld {frameId:
  <main frame>, worldName: "bathysphere", grantUniversalAccess: false}`, `Runtime.addBinding {name,
  executionContextName: "bathysphere"}` (a new binding name and nonce each time) and `Runtime.evaluate` of
  `shim-store.js` in that world's context, which evaluates to its handler `{receive(m), stop()}`. Only that world
  has the binding; binding calls from any other context are dropped as in §7.1.
- `shim-store.js` (`packages/shim-store`, shipped in `share/bathysphere/shim/`) draws with `@bathysphere/renderer`
  inside a closed shadow root on a plain `div` it appends to the document element (a page cannot make it a custom
  element of its own; it is appended again if the page removes it): one fixed box at each of the six positions, each
  section under a bar with its plugin's name and "Bathysphere plugin", at most 480 px wide and 40% of the viewport high
  (scrolling), and a section's modals over the page. Pointer and touch input only; no media, links or `setting` nodes.
  An element-look plugin's section (§6.8) is drawn display only, again whole with each tree, in a closed shadow root
  of its own on a host confined as §6.8 rule 10 confines a mount (`contain: layout paint`, `isolation: isolate`,
  `!important`), so nothing it draws, `position: fixed` included, leaves its box and neither the store's nor the
  renderer's CSS reaches it. There, under an inner element with `data-bs-plugin="<plugin id>"`: its elements,
  attributes, inline styles, class names as written and `style` elements, and its checked stylesheets (§6.9,
  `@scope`d to `[data-bs-plugin]`); Steam's components as a `div` around their children. Never, whatever the case of
  its letters, a handler, `ref`, link, custom element, `img`, `video`, `audio`, form control, SVG animation or `use`, a
  `src`, `href`, `poster` or `data-bs-` attribute, a rich text's `doc`, nor what §6.8 never draws; a string naming
  host media (`asset:`, `data-sha256:`) in its CSS or inline styles becomes `about:invalid`. hostd refuses a modal
  (`ui.modal.open`), a `ui.event` and a `ui.ref` of such a section (`EINVAL`). It is not measured by §6.8 rule 15's
  paint budget, which its confinement makes unneeded, but a plugin whose look the frame backstop turned off gets §6
  trees there too.
- The page's own scripts cannot read or change what is drawn, but they can hide or cover it, and they see keys typed
  into a section's text fields. So a store page is display only: no host dialog is ever shown there (a plugin's
  `ui.openUrl`, `ui.confirm` or `ui.details` goes to another renderer showing the plugin, else fails as with none), and
  a press there is no user activation (§5.3).
- Messages as §7.1: the page sends `hello {}`, then for its sections `surface.open` (`surface` `storePageSection`,
  `ctx.appid` the page's app, a section of the latest `store.sections`; else `EPERM`), `surface.close` and `ui.event`;
  any other op is `EINVAL`. hostd pushes `store.sections {appid, sections: [{plugin, pluginName, id, title,
  position}]}` after `hello` and whenever plugins or `layers.l3` change (L3 off: none), and the sections'
  `surface.tree`, `modal.open` and `modal.closed`, and `styles {plugin, sheets}` of a plugin with a section there, when
  the sections are pushed and whenever its `ui.styles` set changes. A section's ctx is the app ctx `{appid, name,
  isShortcut, installed}` (§5.2); its connection gets an element-look plugin's element trees (`format: "elements"`,
  §5.2; counted as the store page's own document, §6.8 rule 3) and every other plugin's §6 trees, as the web UI does.

## 8. hostd API (HTTP + WebSocket)

### 8.1 Transport and auth
Threat model: same-uid native processes (games, anything started through launch options) are equivalent to the
user and out of scope; they could edit `state.json` directly. Bathysphere's boundaries are plugins (sandbox and
broker; what they draw in Steam also through hostd's checks of element trees and CSS and shim-l3's mounts, §6.8,
§6.9), web and remote clients (token and op access), Steam's JS realm and web pages (§7.1), and other uids
(socket modes, the §4 CDP listener check). Root is the exception: same-uid processes must not get it, so a
root-action approval needs an administrator's password, which `bathys-helper` checks itself (§12). A program
running as the user can still obtain that password: it can replace Bathysphere's user-level binaries or unit,
read X11 input, or edit the release folder before `sudo bash install-helper.sh`. The helper protects root only
from programs that never see the password.
- Unix socket `hostd.sock` (HTTP/1.1; WebSocket upgrade at `/api/ws`): trusted local clients (CLI, overlay, Home).
  Peer credentials must match hostd's uid. Only these clients may answer consent prompts (`consent.answer`).
- TCP `127.0.0.1:33771` (only while `web.enabled` or `remote.enabled`, §4) serves the web UI; the LAN port
  `0.0.0.0:33772` (HTTPS, §8.5) serves paired phones. There are no cookies: browsers send a 127.0.0.1 cookie
  to every port, other uids' services included, so hostd sets none and a `Cookie` header is never a
  credential. A credential is the token (`Authorization: Bearer <token>`; on the LAN port a device token),
  `?token=<token>` on `GET /` only (the first page load), or, on the `/api/ws` upgrade, where browsers cannot
  set headers, the WebSocket subprotocol `bathysphere.token.<token>` offered together with `bathysphere.v1`;
  hostd then selects `bathysphere.v1`, so the token is never echoed, and a token subprotocol without
  `bathysphere.v1`, or more than one, → 403. `/plugin-assets/`, `/media/` and `/api/ws` need a credential
  (else 403; on the LAN port an `/api/ws` without one is the unpaired session of §8.5); `/` and `/app/*` are
  served without one, because the page and its code hold no data. A presented credential that is not valid,
  or two that disagree, → 403 on every path. `Host` must be `127.0.0.1:<port>` on the loopback port, or an IP
  literal of one of the device's interfaces with `:<port>` on the LAN port, `<port>` being the port that
  listener bound (else 403). `Origin` must be absent or equal the scheme and `Host` of that request (else 403).
  Every TCP response carries `Cross-Origin-Resource-Policy: same-origin`. The token is never served over HTTP.
  No CORS headers are sent.
- TCP limits: at most 64 connections per listener; a TLS handshake must finish within 10 s; each request's
  headers must arrive within 5 s, and a kept-alive connection idle for 5 s is closed. One peer may hold at most
  8 connections that have not yet made an authenticated request (on the loopback port a peer is the uid that
  owns the far end in `/proc/net/tcp*`, an unknown owner counting as one peer; on the LAN port the peer's
  address); a further one is closed at accept, so other uids, which have no token, cannot fill the listener.
- Static (both sockets): `GET /` and `/app/*` → web UI; `GET /plugin-assets/<id>/<path>` → package assets
  (raster images re-encoded, §6.4); `GET /media/<id>?u=<URL>` → re-encoded images (§6.4; 404 unless allowed).
  `/` and `/app/*` carry `Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self';
  img-src 'self' blob:; media-src blob: <the https origin of each @steam-media member>; connect-src 'self' <the same
  origins>; font-src
  'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`, `Referrer-Policy: no-referrer` and
  `X-Frame-Options: DENY` (DASH manifests and segments are fetched, and MSE plays from `blob:` URLs). The page
  keeps the token in sessionStorage and removes `?token=` from its URL with `history.replaceState` before any
  request that could carry it. It fetches `/plugin-assets/` and `/media/` with `Authorization` and draws the
  bytes from `blob:` URLs, which it revokes when the renderer is destroyed. Assets and media carry
  `Content-Security-Policy: sandbox;
  default-src 'none'`, `X-Content-Type-Options: nosniff`, allowlisted types only. The LAN port serves only `/`,
  `/app/*`, `/plugin-assets/*`, `/media/*` and `/api/ws`.

### 8.2 WebSocket messages
Request `{"id":1,"op":"plugins.list","p":{}}` → response `{"id":1,"ok":true,"v":...}` or `{"id":1,"ok":false,"e":{code,message}}`.
Server push: `{"ev":"<name>","p":{...}}`. Ids are integers 0..2^53−1. Unknown op or invalid params → `EINVAL`;
an op (or setting) the client may not use → `EPERM`. `hello` comes first: any other op before it → `EPERM`
(an unpaired LAN connection sends none and may use only `remote.pair.complete`), and a second `hello` →
`EINVAL`. The client kind it names is not trust: trust comes from the socket (§8.1).

Ops:
```
hello {client:"cli"|"overlay"|"home"|"web", version, homeAppid?} -> {hostVersion, api:"1.2.0", trusted:bool}
health {} -> {layers, isolation, kernel, steam, gamescope, hardware, debugFlag, cdp, restartTracker, web, l3, safeMode, focusAppid?, media?}
plugins.list {} -> [{id, name, version, enabled, state, robustness, source, contributes, permissions, granted, surfaces, lateReplies, settings?, icon?, shimCallsSuspended?}]
plugin.enable {id} -> {} ; plugin.disable {id} -> {} ; plugin.uninstall {id, purge?} -> {} ; plugin.rollback {id} -> {consent?}
plugin.settings.get {id} -> {<key>: value} ; plugin.settings.set {id, key, value} -> {}
plugin.logs {id, lines?} -> [{ts, level, msg}]
install.start {source:"catalog", id, version?} | {source:"file", path} -> ConsentRequest
consent.answer {consentId, accept:bool, keepData?:bool} -> {}
consent.pending {} -> [ConsentRequest]
update.check {} -> [{id, from, to, needsConsent}] ; update.apply {id} -> {consent?}
store.catalog {refresh?:bool} -> {plugins:[CatalogEntry], fetchedAt} ; store.search {q, category?} -> [CatalogEntry]
surface.open {plugin, surface, id, ctx} -> {inst, tree, rev?} ; surface.close {plugin, surface, id, inst} -> {}
ui.event {plugin, surface, id, inst, handler, value?, rev?} -> {}
ui.setting {plugin, surface, id, inst, key, value} -> {}
link.open {plugin, surface, id, inst, href} -> {opened} ; copy.done {plugin} -> {}
dialog.answer {dialogId, value} -> {}
command.run {plugin, id, ctx?} -> {} ; menu.run {plugin, id, ctx} -> {}
settings.get {} -> {<key>: value} ; settings.set {key, value} -> {}
safemode.set {on:bool} -> {}
overlay.toggle {} -> {} ; overlay.show {} -> {} ; overlay.hide {} -> {}
steam.restart {} -> {}
remote.pair.start {} -> {code, expiresAt, fingerprint} ; remote.pair.complete {code, deviceName} -> {deviceId, token} ; remote.devices {} -> [{deviceId, name, pairedAt, lastSeen?}] ; remote.revoke {deviceId} -> {}
doctor.run {ids?, consent} -> {runId} ; doctor.status {runId} -> {state, results, step?} ; doctor.answer {runId, step, answer, note?} -> {}
hardware.state {} -> {provider, knobs:[{knob, backend, owner, lease?, overridden, coWriters:[string], lastReadBack?}]} ; hardware.release {knob} -> {} ; hardware.takeControl {knob} -> {} ; hardware.lease.move {knob, plugin} -> {} ; hardware.confirm.reset {plugin, knob?} -> {}
actions.list {plugin?} -> [{plugin, action, title, type, description, everyone, approvedAt, runs}] ; actions.forget {plugin, action?} -> {}
```
Access: trusted clients only: `consent.answer`, `consent.pending`, `steam.restart`, `safemode.set`,
`remote.pair.start`, `remote.revoke`, `doctor.*`, `install.start {source: "file"}`, `plugin.rollback`,
`hardware.release`, `hardware.takeControl`, `hardware.lease.move`, `hardware.confirm.reset`, (Phase D)
`actions.list`, `actions.forget`, and `settings.set` of the trusted keys (§4). Not for remote devices (`EPERM`):
`remote.devices`, `install.start`, `plugin.uninstall`, `plugin.rollback`, `plugin.enable`, `update.apply`,
`settings.set`. Unauthenticated, LAN
port only, 10 attempts per minute: `remote.pair.complete` (after 5 wrong codes the pairing code is spent). Any
authenticated client: the rest. `ui.event`, `ui.setting`, `link.open` and `surface.close` are accepted only from a
connection that has that surface instance (or modal) open, and `dialog.answer` only from the connection that
received that dialog (else `EPERM`). `homeAppid` in `hello` is accepted only from client `home`. `copy.done`:
any authenticated client (not an unpaired LAN session), at most 4 per connection in any 1 s (`ERATE`; a refused
one does not count; the window ends with the connection), `plugin` an installed plugin (else `EINVAL`); hostd
then refuses every plugin's `clipboard.write` for 60 s (§5.3), and the plugin is not told.

Result shapes:
- `health`: `layers` `{l0, l1, l2, l3}` each `{state: "ok"|"degraded"|"off"|"unavailable", reason?}`;
  `isolation` the last sandbox's `{bwrap, landlock_abi, seccomp, cgroup, reason?}` or `null`; `kernel`
  `{landlockAbi: int|null, lsm: [string], userns: bool}`; `steam` `{running, build?, uptimeS?}` (`build` the
  CLSTAMP string); `gamescope` `{present, actionBinding}`; `hardware` `{steamosManager: "present"|"absent",
  interfaces: [{name, backend: "local"|"remote", owner?}], ppd: "present"|"absent"|"unauthorized", provider:
  {busName, name, version, api, device, state, grants: "ok"|"partial"|"missing"}|null, daemons: [{name,
  present, authenticated}], knobs: [{knob, backend, owner, lease?, coWriters: [string], overridden,
  lastReadBack?: "ok"|"mismatch"}], warnings?: [string]}` (`warnings` the hardware probes' findings, such as a
  backend that did not answer, the provider's identity problems, provider ranges wider than hostd's device
  table, or seat0's active session not being this user's; at most 8 of at most 300 chars, absent when none,
  Home lists them, and they do not change `layers.l0`; `busName` the provider's unique bus name; `owner` in
  `interfaces` the relaying remote's bus name, `steamos-manager-remote:unknown.remote` for an unnamed remote;
  provider `state` and the knob fields as `system.hardware.get`, §5.3, with `owner` the owning bus name and
  `lease` the holder's plugin id); `debugFlag` `{present, owner: "bathysphere"|"decky"|"user"|"none"}`; `cdp`
  `{bind: "loopback"|"any"|"foreign"|"closed"|"unknown", originCheck: bool|null, otherClients: [string],
  dropped: int}` (`otherClients` from a host table of known CDP users detected by unit or process, e.g.
  `decky`); `restartTracker` `{lines: int}`; `web` `{bound}`; `l3` `{dataPack: string|null, packSource?:
  "release"|"developer", bundler?, points: [{point, ok, reason?}], lookOff?: [{plugin, frameMs}]}` (`dataPack`
  `<id>@<version>` of the anchor pack shim-l3 took, §7.1; `lookOff` the plugins whose element look the frame backstop
  turned off, §6.8 rule 15, absent when none); `safeMode` bool; `focusAppid` the appid of the current focus ctx (§5.2), absent
  when there is none; `media` `{state: "idle"|"running"|"unavailable", reason?, images, errors, timeouts}`:
  `idle` before the first image and after the worker's idle stop, `running` while the media worker runs,
  `unavailable` with `reason` when no worker is configured, it cannot be set up, or it is paused after
  repeated crashes; `images` re-encoded images, `errors` refused or failed re-encodings (an input over 10 MiB
  included), `timeouts` re-encodings that ran out of time, all since hostd started (cache hits are not
  counted). A change of `focusAppid` or of `media.state` sends `health.changed`.
- `plugins.list` entry: `state` `"running"|"stopped"|"crashed"|"suspended"|"revoked"`; `robustness`
  `"outsideSteam"|"stableApi"|"mayPause"`; `source` `"catalog"|"file"`; `contributes` the manifest's
  (instructions included, each step with hostd's `runsCode` flag); `permissions` and `granted` name lists;
  `surfaces` `[{surface, id, title, status: "works"|"paused"|"unavailable"}]` (an L3 surface is paused when its
  own Steam point is, §7.1, and works while its layer is on and healthy otherwise; any other surface follows its
  layer; it changes with `health.changed`); `lateReplies` the count of
  dropped late replies (§5.2); `settings` the installed manifest's `settings` (absent when it has none; the
  settings form is generated from it); `icon` `/plugin-assets/<id>/<manifest icon path>`, which serves the
  re-encoded manifest icon (absent without one); `shimCallsSuspended` true while the crash breaker suspends the
  plugin's `steam.call` and `steam.store.get` (§4; absent otherwise; `plugin.enable` on the enabled plugin lifts
  it). `state` is the first that holds of `revoked`, `suspended`, `running` (also while starting), `crashed`
  (also while a restart is pending) and `stopped`.
- `ConsentRequest` (install.start, update.apply and plugin.rollback result, consent.pending entry,
  consent.request push): `{consentId, plugin: {id, name, version, description, authors, icon?}, source:
  "catalog"|"file", sha256?, robustness, permissions, network: [{host, reason?, when?}], media: {images, video,
  groups: {<group>: [host]}}, events, background: bool, launchOptions: {vars: [{name, values}], args:
  [string]}|null, homeRead, envRead, userUnits, systemRead, hardware: [{permission, lines: [string]}],
  instructions: [{id, title, admin, runsCode}], update?: {from, addedPermissions, changed: [field]},
  replacesSource: bool}`; `icon` a hostd path that serves the re-encoded icon; `sha256` (of the `.bpk`) for local
  packages; `hardware` (Phase H) has one entry per requested `system.performance`, `system.power.advanced`,
  `system.battery`, `system.fan` or `system.profiles` permission, with host-written lines stating this device's
  envelope from hostd's bounds table, or "Not available on this device" (§4 Consent); `changed` ⊆ `network`,
  `media`, `events`, `background`, `launchOptions`, `homeRead`, `envRead`, `userUnits`, `systemRead`,
  `instructions`; `replacesSource` is true when a local
  package replaces a catalog-installed plugin or the reverse, and then `consent.answer` `keepData` (default false)
  says whether the plugin keeps its data, openUrl approvals, root-action approvals, hardware confirms and hardware
  rules (§4). Phase D adds `backend: bool`, `programs`, `actions` (`[{id, title, type, description}]`, the
  description host-written, §12), `steamWrites` (`[{method, reason, background}]`), `routes` (`[{id, title}]`) and
  `upstream?` (`{repo, commit, checked}`, `checked` true for a catalog package), and `changed` may name
  `backend`, `programs`, `actions`, `steamWrites` and `routes`. Host API 1.2.0 adds `lines` (`[{id, values}]`, the
  prompt in order, §4.1), which every renderer shows in place of its own words for the other fields, and words
  `hardware`'s lines as the text of the §4.1 lines the prompt shows under each permission (this device's `hw.*`
  lines; `system.profiles`: its own line).
- `update.check`: `needsConsent` is advisory, from the catalog's data (permissions, network, media; Phase D also
  `backend`, `programs`, `actions`, `steamWrites` and `routes`): true when the update adds a permission or changes
  one of those (whether there is a `backend`; `programs`, `actions`, `steamWrites` and `routes` as listed, in
  order).
  `update.apply` computes the exact change from the downloaded manifest; when it needs consent (§4), hostd creates
  a ConsentRequest, pushes it as `consent.request` and returns it as `consent`; the update installs when it is
  accepted. `plugin.rollback` does the same when the rollback target's consent fields differ (§4).
- `CatalogEntry`: §9.1; `icon` names the catalog's TUF target, and v1.1 serves no catalog icons, so clients draw
  a generic icon until the plugin is installed (then `plugins.list` `icon`). `store.search` returns matching
  entries in catalog order. `fetchedAt` Unix ms or `null`.
- `surface.open`: `ctx` from the renderer is `{appid}` for game-page sections and `{}` otherwise; hostd builds
  the full §5.2 ctx and opens or joins the surface instance (§5.2). The result `tree` is validated (an error card
  if the plugin's tree was invalid). One connection shows at most 64 surface instances at a time: a
  `surface.open` that would open or join a 65th → `EBUSY` (opening one it already shows is allowed).
  `surface.close` and `ui.event` for a modal use `surface: "modal"`, `id: modalId` and no `inst`.
- `ui.event`: `handler` must be in the newest or previous delivered tree of that instance (§6.2); `value` per node
  type (`onToggle` bool, `onIndexChange` integer), and in an element tree the cut-down event of §6.8 rule 6.
  (Phase D) An element-tree instance's or modal's trees carry `rev` (in the `surface.open` result, `surface.tree` and
  `modal.open`), a number hostd gives each tree it delivers, and shim-l3 sends with each `ui.event` the `rev` of the
  tree it drew that handler from; which events are user activations follows §6.8 rule 6.
- `ui.setting`: `key` must be in a `setting` node of the instance's delivered tree and `value` of that setting's
  type (else `EINVAL`); hostd then applies it like `plugin.settings.set` and delivers again the trees that show
  it (§6.2). From shim-l3, a `when` toggle → `EPERM`.
- `link.open`: `href` must be a link in the sanitised `doc`, or (Phase D) an `a` `href` of the element tree, hostd
  delivered for that instance (else `EINVAL`);
  hostd then runs the `ui.openUrl` flow (§5.3) with this op as the user activation; result as `ui.openUrl`.
- `doctor.run`: `consent` is `{<flag>: bool}` with the flags of the checklist's `consentFlags` (at least
  `includeGameNames`, `screenshots`, `hardwareWrites`, `steamRestart`, `l2`, `l3`); an unknown flag → `EINVAL`.
  `doctor.status`: `state` `"running"|"waiting"|"done"|"error"`; `results` `[{id, status}]` (§10.1 statuses);
  `step` the human step being waited for `{id, say, options}` with `options` `[{value, label}]` (1–8 entries).
  `doctor.answer`: `answer` is one of that step's option values; `note` ≤ 1,000 chars.
- `command.run`: without `ctx` hostd uses the focus ctx (§5.2); a given `ctx.appid` must have an app ctx (§5.2); an
  unknown command → `ENOENT`. `menu.run` needs `ctx.appid` (else `EINVAL`) and gets the full app ctx.
- `remote.pair.start`: `fingerprint` is the SHA-256 of the LAN certificate (§8.5) as colon-separated hex.
- `plugin.logs`: `lines` default 200, at most 2,000; entries `ts` Unix ms, `level`, `msg`. `remote.*` times
  are Unix ms. Every op with no result
  returns `{}`.
- `dialog.answer`: `value` is a bool for confirm, openUrl and hardware dialogs (`true` = OK, Open or Allow),
  `null` for details, and for an action dialog `{password, everyone}` to allow or `null` to decline (§12).
- `actions.list` and `actions.forget` (Phase D): §12.
- Hardware ops (Phase H): `knob` is a §11.2 knob id (else `EINVAL`); `hardware.state` has the shapes of the
  health `hardware` `provider` and `knobs`. `hardware.release` ends the knob's lease, whoever holds it (§4).
  `hardware.takeControl` clears the knob's override and asks its backend to apply the held value once (the
  provider's `TakeControl`). `hardware.lease.move` ends the holder's lease and gives the lease to `plugin`, which
  must hold the knob's permission (else `EINVAL`); hostd then applies that plugin's rules for the knob (§11.8).
  `hardware.confirm.reset` withdraws the plugin's remembered hardware confirms (only `knob`'s when given). A user closing a modal sends `surface.close {plugin, surface: "modal", id: modalId}`. Dialog and modal
  pushes go only to the target renderer connection (§5.3); `consent.request` and `doctor.progress` only to trusted
  clients.

Pushes: `surface.tree {plugin, surface, id, inst, tree, rev?}`, `toast {plugin, pluginName, title, body?, durationMs?}`
(drawn with the plugin's name and icon; `durationMs` the plugin's `toasts.show` value, else 4,000; hostd always
sends it, and a push without it means 4,000),
`plugins.changed {}`, `health.changed {}`, `consent.request {ConsentRequest}`,
`overlay.visibility {shown}`, `dialog.open {dialogId, plugin, pluginName, kind:
"confirm"|"details"|"openUrl"|"hardware"|"action", over?, title, body?, lines?, ok?, cancel?, destructive?, url?, domain?,
confirm?, knob?, prompt?}` (`over` the modal id it covers; for `openUrl`: `url`, `domain` the registrable domain,
`confirm` whether it is a confirm, §5.3; for a `confirm` hostd writes itself, `steam.storage.clear`'s, `true`: hostd
refuses an OK within its 1 s input delay, and shows it after a dismissed modal, since it follows a press of its own; `hardware` is a §4 hardware confirm with host-written text and `knob`,
sent only to Home and overlay connections; `action` (Phase D) is a §12 root-action approval with its §4.1 lines as
`prompt`, sent only to Home connections; a host dialog of no plugin, such as the Steam restart confirm,
carries `plugin` `io.github.featherwolf.bathysphere` and `pluginName` `Bathysphere`, §3.2),
`dialog.closed {dialogId}`, `modal.open {plugin, pluginName, modalId, surface, id, inst, tree, rev?}`,
`modal.closed {plugin, modalId}`,
`doctor.progress {runId, id, status}`, `hardware.changed {knob}` (Phase H: that knob's entry in the hardware.state
result changed), `consent.resolved {consentId, accepted:bool}` (sent when a pending consent request is answered
or withdrawn: declined, replaced by a newer request for the same plugin, expired, or its plugin uninstalled or
revoked; `accepted` is true only when the change was accepted and applied; to trusted clients and to the
connection whose `install.start`, `update.apply` or `plugin.rollback` created it), `route.open {plugin, id}` (Phase D:
open the plugin's route full-screen, §5.6, §8.3; only to the connection the page opens on), `route.close {plugin, id}`
(Phase D: close that page as B does, §5.6; only to the connections showing it).

### 8.3 Overlay and Home (bathys-overlay)
Native egui app, two modes, both clients over the unix socket (`home` or `overlay`, trusted).
- **Home** (`--mode home`) is the primary L1 surface in goal 1. It is a non-Steam shortcut: `bathys home add`
  (alias `install`) writes it to the first native Steam installation in the home folder, else the Flatpak one,
  only while Steam is not running (else exit 4; Bathysphere never restarts Steam for it). It first records
  `{shortcut: <appid>}` and the paths it creates in the install manifest (§9.4). It writes `homeAppid` to
  `state.json` only while hostd is not running: while hostd runs, `state.json` is hostd's, and hostd learns the
  appid from Home's `hello`, records it itself, and also recognises Home's shortcut by its exe. `bathys home
  remove` (alias `uninstall`) mirrors this, while Steam is not running, for every account of every Steam
  installation in the home folder, native and Flatpak (`--account <id>` limits it to that account; an id no
  installation has is a usage error). With several accounts and no login record naming one, `home add` needs
  `--account <id>`. Before Bathysphere first changes a user's `shortcuts.vdf`, it saves the file as it was, once,
  as `shortcuts.vdf.bathysphere-backup` next to it, by hard-linking a temporary file into place: if anything is
  already at that path (an earlier backup, a file Bathysphere did not make, a symlink), no backup is written and
  that entry is never followed or overwritten. `shortcuts.vdf` itself is replaced atomically. The user can instead
  add `$prefix/bin/bathys-home` in desktop Steam.
  Steam starts it in an `app-steam-app*` scope; it talks only to hostd, never to steamos-manager or CDP. Home
  accepts no command-line arguments other than `--mode home` and `--tester`, ignores any others, and reads no
  `BATHYS_*` variable except `BATHYS_HOME` (tests).
- Home is no app: hostd identifies Home's shortcut (the recorded appid, the `homeAppid` Home reports in
  `hello`, or a shortcut whose exe is Home's binary) and never reports it in `steam.apps.current`,
  `steam.apps.list`, `steam.apps.running`, `app.started`/`app.stopped`, `steam.callback` (§7.2) or any ctx, and
  refuses it as a plugin's app (`ENOENT`, §5.3, §7.2). Home has focus while
  gamescope's focused app is Home's appid; then the panel and Quick Access tab ctx is the game that ran before
  Home, if it still runs, else absent. Host screens and strings are English in v1.1.
- **Overlay** (`--mode overlay`) has the same screens, is built, and has no default trigger (§8.4). It accepts
  `--start-hidden` (start unmapped) and `--overlay-slot steam|external` (default `steam`); hostd passes
  `external` only when its gamescope probe finds a version older than 3.16.30.2 and a root window at most 1,200
  px wide (those builds give the `STEAM_OVERLAY` slot only to a window wider than 1,200 px), else `steam`.
  Without hostd it hides at once and exits after 2 s (after 15 s when it never connected). Goal 1 does not
  depend on it.
- Screens: plugin list (robustness label and live status), plugin page (its panels; game-page sections for the
  ctx appid, else a game picker; quick access tabs; commands; settings form generated from `settings`; its
  Run-this-yourself cards; its admin-action approvals from `actions.list` with their last runs, a Revoke for each
  and Revoke all (`actions.forget`; nothing shown without the helper); "Re-enable Steam functions" after a
  crash-breaker trip, §4), store (only when
  `catalogUrl` is set), updates, host settings (layers with the debug-port notice and its warnings; web UI;
  remote pairing with the certificate fingerprint; developer mode; Restart Steam under the §4 rule; "Restart
  Bathysphere in safe mode"), Hardware (Phase H: the §4 knob table with Release, Take control, Move lease and
  Reset confirm, the provider's state and removal card), health (with `health.hardware.warnings` and
  `health.media`), consent prompts, the root-action approval prompt (Home only, §12: drawn above everything but
  consent prompts), host dialogs (hardware confirms included) and modals, and the tester
  screens (`--tester`, §10.1: the device checks, and a Key test screen for the kits' key-echo checks: it lists
  every key press and release Home receives while it is the focused app (by X keysym; a held key's autorepeat
  is not listed as presses) and every gamepad button press and release read from the pad (also while the
  overlay is shown), with counters and a count of presses of the chord's key, and shows the key to bind
  (`overlay.chord`, else the §8.4 first-run binding Ctrl+Shift+XF86Launch9); B leaves it). Draws UI trees with
  the §6 rules; media in reduced form (§6.5).
- Run-this-yourself card: the instruction title; a red "Administrator command" banner when `admin`; each shown
  step's text, its command in a code block with a Copy button (and a second red "Downloads or runs code" banner
  when hostd flagged it, §3.2), its URL with a QR code, and its sha256; the fixed footer "Bathysphere never runs
  these for you." Built from the installed manifest only (an `instructions` node may only choose which steps
  show); the same card is drawn by every renderer.
- Frames: Home draws only when something changes, except where Steam draws its menu inside Home's window (its
  overlay library in `LD_PRELOAD` and no `GAMESCOPE_WAYLAND_DISPLAY`: started from Steam on a desktop, Big Picture
  or not), where Home presents about 60 frames a second so that menu keeps working; in Game Mode gamescope draws
  the menu as a layer of its own.
- Input: gamepads through gilrs (Steam Input gives the shortcut a virtual pad). Home and the overlay pick pads as
  SDL does, so a press is not read twice: Steam's virtual pad (28de:11ff) only with
  `SDL_GAMECONTROLLER_ALLOW_STEAM_VIRTUAL_GAMEPAD`, which Steam sets for what it starts, and no other pad that
  `SDL_GAMECONTROLLER_IGNORE_DEVICES` lists (or only those in `..._EXCEPT`); each pad's stick separately, and a pad
  that goes away releases every held direction. Keyboard (§6.6 keys),
  mouse/touch. When a `textField` gets focus, Home hands `steam://open/keyboard` to Steam (L0) to open the
  on-screen keyboard (to be confirmed by kit v1); the root-action password uses Home's own on-screen keyboard
  (§12): every printable ASCII character in a US layout with Shift, Space and Delete, used with the gamepad or
  touch; no other text input or paste reaches the field; while the prompt is shown any plugin text field being
  edited stops, no text, paste or key reaches a plugin, and Home logs no keys or focus moves (nor in the frame after
  it closes).
  Plugin panels and modals always carry the plugin's name bar (Phase D).
- Route pages (Phase D, §5.6, §7.3): on `route.open {plugin, id}` for a route the plugin declares, Home and the
  overlay (which shows itself when hidden) draw the page full-screen: the plugin's `route` surface under a bar with
  the plugin's icon, its name and "Bathysphere plugin", in place of the header and the rail. B returns to where the
  user was and closes the surface, and so does `route.close {plugin, id}` while that page is on top (§5.6). A plugin
  page lists its routes under Pages; choosing one opens the same page.
- Rendering: GL with a required software fallback; no dependency on gamescope's WSI layer. Sizes and scale
  follow the gamescope root window in overlay mode (Deck 1280×800, OXP3 1920×1200) and the window in Home.
- In overlay mode it sets on its X11 window: `STEAM_OVERLAY=1`, `STEAM_INPUT_FOCUS=1` while shown (0 when hidden),
  `GAMESCOPE_EXTERNAL_OVERLAY` instead of `STEAM_OVERLAY` with `--overlay-slot external`. While shown it is full
  root width with `STEAM_INPUT_FOCUS=1`,
  following gamescope's rule "width ≥ root width or STEAM_INPUT_FOCUS" (present in 3.16.30.2, 3.16.31 and
  3.17.0). It is unmapped when hidden and hides itself on B from the root screen.

### 8.4 Chord trigger
There is no default chord (`overlay.chord` is null). `overlay.chord` (trusted clients only, §4), when set, is a
keysym with modifiers in lowercase joined by `+` (modifiers ⊆ `ctrl`, `shift`, `alt`, `super`; the last token an
X keysym name, e.g. `ctrl+shift+xf86launch9`), ≤ 64 chars, with at least one modifier unless the keysym starts
with `xf86`; keysyms for Return, space, Escape, Tab, BackSpace and the arrow keys are refused (`EINVAL`). hostd
binds it through gamescope's `gamescope_action_binding` protocol (when the probe finds it on
`$GAMESCOPE_WAYLAND_DISPLAY`) and toggles the overlay when it fires. Both `no_block` meanings are handled (probe at
startup by version list). First-run binding uses a per-game controller layout on the Home shortcut (back button
to Ctrl+Shift+XF86Launch9). A global Guide Button Chord Layout entry is optional, is documented as account-wide
and may be missing in Deck Game Mode, and must not be Steam+L1 (Deck magnifier), Steam+R1, Steam+X, Steam+B or
Steam+L2/R2. On InputPlumber devices a hardware key can be mapped to the keysym; InputPlumber is not a §11
backend in v1.1, so Bathysphere only shows a host Run-this-yourself card for this and never changes InputPlumber
itself. Other
triggers: `bathys overlay toggle` (bindable in Steam Input as a command), the Home app, the web UI.

### 8.5 Remote (phone) access
Off by default. When on, hostd also listens on `0.0.0.0:33772` with HTTPS only (TLS 1.3; a self-signed P-256
certificate created the first time remote is turned on, `state/remote-cert.pem` and `state/remote-key.pem` 0600;
Home shows its SHA-256 fingerprint next to the pairing code). There is no plaintext listener. A device is
accepted only after pairing: a trusted client shows a 6-digit code (`remote.pair.start`, digits with leading
zeros, valid 2 minutes); after 5 wrong codes that code is spent. An unpaired `/api/ws` session may send only
`remote.pair.complete` (at most 4 such sessions, each closed after 2 minutes; the 10-per-minute limit counts across
connections; at most 32 paired devices). The phone sends the code with `remote.pair.complete
{code, deviceName}` (`deviceName` 1–64 chars); hostd issues a per-device token (stored hashed) and the code is
spent. Device tokens expire after 30 days unused. The phone keeps its token in sessionStorage, or in localStorage when
the user ticks "Remember this phone" at pairing. Remote devices can never answer consent prompts, list paired
devices or change host settings, and may not use the ops §8.2 denies them; `remote.revoke` is trusted-only. An
openUrl approval given on a remote device covers only that call (§5.3).

## 9. Store and catalog

### 9.1 Catalog repository (static files, TUF)
```
metadata/1.root.json root.json timestamp.json snapshot.json targets.json   (TUF; delegation "plugins" for packages/*)
targets/index/catalog.json                 all plugins (shape below)
targets/index/revocations.json             {"revoked":[{"id","versions":"<semver range>","reason","action":"disable"|"uninstall"}], "providers":[{"name","versions","reason"}]}
targets/packages/<id>/<id>-<version>.bpk
targets/icons/<id>.png
```
`catalog.json`: `{"catalogVersion": 1, "plugins": [{id, name, description, authors, categories, icon?, versions:
[{version, api, robustness, permissions, network, media?}]}]}`; `network` lists hostnames (object entries flattened
to their `host`), `media` is the manifest's. Revocation ranges compare by semver precedence including pre-releases
(`<1.2.1` also revokes `1.2.1-beta.1`; fail closed). `providers` entries (Phase H) name a Hw1 provider by its
`ProviderName` and a semver range of its `ProviderVersion` (§11.5); they only add refusals (§4 Revocation).
`revocations.json` is strict: unknown members and repeated member names refuse the file; `reason` is 1–300 chars; a
provider `name` is a Hw1 `ProviderName` (the pattern in `schemas/hw1.xml`) and `versions` a semver range;
`providers` may be absent. The catalog never carries provider binaries, device profiles, steamos-manager files,
udev or tmpfiles rules. Phase D adds `backend?` (`true` when the manifest has one), `programs?`, `actions?`,
`steamWrites?`, `routes?` (`contributes.routes`) and `upstream?` (the manifest's, each left out when empty or
absent) to each `catalog.json` version and to the target custom metadata, so the store shows them before install
and the client checks them (§9.2). Target custom metadata
for a `.bpk`: `{id, version, api, permissions, network, robustness, layers, sourceCommit, review:{reportTarget,
approvedBy, date}, rollout:{percent, since}}`. Roles: root 3-of-5 offline keys;
targets and the `plugins` delegation signed in the release job after a maintainer's approval; snapshot and
timestamp online keys, timestamp expires in 1 day. Clients pin `root.json` shipped with hostd and update it through
TUF.

### 9.2 Client (bathys-store)
Uses the `tough` crate. `refresh()` → verify and cache metadata in `state/tuf/`; `catalog()`; `download(id, version)` → bytes
verified by TUF length+hashes; then `Package::open` checks (§3.1) and `Manifest` validation; the manifest's id, version,
api, permissions, network hosts, layers and robustness (Phase D: also `backend`, `programs`, `actions`,
`steamWrites`, `routes` and `upstream`) must match the target custom metadata. Staged rollout: version is
offered if `u16::from_be_bytes(sha256(seed ‖ id ‖ version)[..2]) % 100 < percent`, where `seed` is the 32 bytes decoded
from `rollout.installSeed`, `id` its UTF-8 bytes, `version` the canonical semver string, `‖` plain concatenation with no
separators; `percent` ≥ 100 always offers, 0 never.

### 9.3 Submission pipeline (store-template/)
PR to the catalog repo adds `submissions/<id>.json` `{id, source:{repo, commit}, build:{cmd?}}`. CI builds the
package from source at that commit in a clean container: it fetches what the lockfile pins without running any
package code (`npm ci --ignore-scripts`; Phase D below), cuts the network, builds, runs `tools/review`
(deterministic checks + LLM review) and uploads the report as a CI artifact. A maintainer reads the report and
approves; the release job builds again in a container that holds no key or token and compares hashes, and a
separate signing job, which receives only the artifact and its hash, signs and publishes. Updates are reviewed as a
diff against the last approved version. Public submissions open only when a second maintainer exists. Packages
carry no build-time secrets. A value a plugin needs at run time comes from the user (`secrets`) or is public in
source. Developer-mode local packages (§4) are not built by the catalog and may differ. tools/review repeats
hostd's install checks for instructions (§3.2) using bathys-proto built for wasm from the same Bathysphere commit
(without it, a high `manifest.proto-unavailable` finding sends the package to a maintainer), also flags URLs
without `sha256` in instructions, rejects `launchOptions` regexes that can match a character outside the §3.2 value
set, and checks that every `when` names a toggle setting. An LLM verdict of reject or needs-changes blocks
publishing unless the maintainer sets `allow_findings`. Additions to bathys-proto's launch-variable list and to
`plugin-callable.json` are host changes, reviewed by a maintainer in this repository, never by the catalog
pipeline.

Phase D:
- Catalog plugins are open source: `license` is an SPDX expression of OSI-approved licences, `source` the public
  repository the build uses, every binary in the package (`programs`, C extensions) is built from source in the
  build, and no code is deliberately obfuscated (bundles the build minifies are fine). The catalog refuses any ELF,
  `.so`, wasm, archive or `.pyc` the build did not produce, and any tarball or path dependency carrying one.
  Developer-mode packages are the user's choice and need none of this.
- A fork (`upstream`) keeps its upstream's licence, notices and credit, and its porting report names each change
  from `upstream.commit` (the manifest, the build, or a genuine incompatibility). Its first submission gets a full
  review of the whole package, not a diff against its upstream.
- Dependencies come only from lockfiles, fetched with no package code run: `package-lock.json` (`npm ci
  --ignore-scripts`), or `pnpm-lock.yaml` with the build image's pnpm (lockfile 6.0: pnpm 8; 9.0: pnpm 9) and
  `--frozen-lockfile --ignore-scripts`; `packageManager` and Corepack are ignored. Every package comes from the
  default registry with a `sha512` `integrity` hash; git, tarball URLs and paths outside the repository are
  refused. Every `.npmrc`, at any depth, may set only `auto-install-peers`, `strict-peer-dependencies`,
  `shamefully-hoist`, `node-linker`, `hoist-pattern`, `public-hoist-pattern`, `dedupe-peer-dependents` or
  `enable-pre-post-scripts` (the layout of `node_modules` and `pnpm run`, never where packages come from,
  credentials or install scripts); any other key, `.pnpmfile.cjs` or `.yarnrc*` refuses the build. Python
  dependencies are the fork's pure-Python `py_modules/` or a `requirements.txt` of source distributions pinned by
  hash, fetched as files by URL and SHA-256 without pip's resolver, and built after the network is cut.
- The frontend builds with `bathys-plugin build --decky` (§5.6), programs with `build.cmd` in the same container
  (no Docker; Decky's `remote_binary` downloads are not fetched).
- tools/review also reviews the backend (its programs, files and network use) and each root action: the type
  and parameters it uses and why it needs root (§12).

### 9.4 Goal-1 distribution
Goal 1 needs no catalog. Plugins install as developer-mode local packages: a trusted client sets
`developerMode`, then `bathys install --file <plugin>.bpk` (consent in the terminal or in Home). Bathysphere
ships as a GitHub pre-release with `bathysphere-<ver>-x86_64.tar.gz` (install.sh, uninstall.sh, Phase D's
install-helper.sh and uninstall-helper.sh, bin/, share/ with the pinned Python and the Decky bridge (§5.5),
LICENSES/), `bathysphere-<ver>-src.tar.gz` (the exact source, as GPL-2.0-or-later requires) and `SHA256SUMS`.
Testers compare the checksum with a value sent over a separate channel. A maintainer makes the pre-release with the release
workflow (`.github/workflows/release.yml`, started by hand with a version): CI builds and checks the release of the
commit it runs on, packs with that commit's `bathys-plugin`, for a device-test pre-release only (the `test_plugin` input, on by default), the test plugin (hostd's end-to-end Decky fork,
`crates/bathys-hostd/tests/fixtures/e2e/decky`, whose page, Steam event and write the device checklist tries), and
makes a draft pre-release of that commit with both tarballs, for a device-test pre-release that test plugin, and a `SHA256SUMS` over them, once
the build's `SHA256SUMS` matches the build job's output. Only the job that makes the draft can write, and nothing is
tagged until a maintainer publishes it. Bathysphere releases bundle no plugins. The workflow reads no secret: a plugin's keys and tokens live with the plugin. The
EnhancedGV fork makes its own draft release, with its package and the package's SHA-256, packed by the `bathys-plugin`
of the Bathysphere commit it pins (which should be the release's commit) and with EnhancedGV's Hasheous app key from
the fork's own repository secret. Anyone with that package can read the key: a developer-mode package may carry one,
a catalog package may not (§9.3).
`docs/device-test.md` is the checklist for the device. The musl binaries (`bathys`,
`bathys-hostd`, `bathys-sandbox`) are linked without symbol tables; runtime.wasm and media.wasm keep their wasm
name sections. `.cargo/config.toml` sets `WASI_SDK=/usr`, so a clean build downloads nothing for the Rust and npm
builds; the Python's sources are downloaded once, each checked against its pinned SHA-256, and kept with the built
interpreter in a cache outside the repository (`~/.cache/bathysphere-release`), keyed by the build script, the
pins and the C toolchain. The release check runs every ELF file of the Python against the glibc ceiling and runs
the interpreter. The root helper (§12) is optional and installed apart, with root:
`sudo bash install-helper.sh` from the release folder writes the §2 helper paths (the program is the release's
`bin/bathys-helper`, which `install.sh` does not copy), reloads systemd, stops a running helper and enables and
restarts the socket; run again from a newer release, it updates the helper and keeps its approvals and log.
`sudo bash uninstall-helper.sh` stops and disables the socket and the service and removes every helper path,
`approvals.json` and the `runs.log` files included (`uninstall.sh` says so while the helper is installed). Both
run only as root and only while systemd answers, and change nothing until every check passed: each folder from `/`
down to `/var/lib`, `/etc/systemd/system` and `/etc/pam.d` (for the uninstall also `/run`) is a real folder that root
owns and only root can write to, and each path they write holds nothing or a regular file root owns (the helper's
folder: a folder root owns; the socket: a socket root owns), never a symbolic link, which they never follow, or
something of another owner: `install-helper.sh` then refuses, `uninstall-helper.sh` leaves it, lists it and exits 1.
`install-helper.sh` writes each file to `.<name>.bathys-new` next to its path (a new file only root can read), gives
it root as owner and its mode (0700 the program, 0644 the units and the PAM file), checks the copied program against
`PAYLOAD.sha256`, labels it `bin_t` where SELinux is on (Bazzite: `/var/lib` is labelled as data, which systemd may
not run), and then renames each into place, the socket unit last. When a later step fails, it removes the
helper's files again (`approvals.json` and `runs.log` stay), so the helper is installed completely or not at all.
Killed at any point, either script can be run again. They guard root against what is at those paths, not against
a program running as the user, which can change the release folder before `sudo` runs (§8.1). Without the helper
root actions answer `ENOTSUP`. `install.sh` never uses sudo, writes only under `$HOME`
and `$XDG_RUNTIME_DIR`, and records every path in the install manifest (§2) before creating it, the
release's empty folders and its `share/` programs (`share/bathysphere/python/bin/`, mode 0755) included,
so uninstall and verify-clean handle the Python like any other file; when the release folder holds
`SOURCE-NOTE` (a test build from a dirty tree), it shows its first line, without control characters,
before it installs anything. hostd appends to the install manifest every path it creates outside
its data, state, cache and run dirs (the debug flag while `debugFlag.owner` is `bathysphere`), and the Home
shortcut entry (`{shortcut: <appid>}`) when Home reports its appid in `hello`. `bathys home add` and `bathys
home remove` record, before they write, what the write creates in a Steam folder that no entry records yet: a
missing `userdata/`, `userdata/<account>/` or `config/` as `{dir}`; a missing `shortcuts.vdf` as `{file,
removeIf: "empty-steam-shortcuts"}`; and the §8.3 backup as `{file, removeIf: "unchanged", sha256}` (dropped
again when the write made none). `bathys home add` also records `{shortcut: <appid>}`, and `bathys home
remove` removes it. Paths are recorded as `install.sh` writes them (the Steam root through `$HOME` as given);
a path recorded in another spelling counts as recorded. `install.sh` records `shortcuts.vdf` and a missing
`config/` of each account in advance, while hostd is still stopped, then starts hostd and runs `bathys home
add`. Only the temporary files of an interrupted write (`.shortcuts.vdf.bathys-tmp-*`) cannot be named in
advance: uninstall removes them, and verify-clean reports them. `uninstall.sh` removes recorded files (one
with `removeIf` only while its rule holds), then recorded directories only if they are empty (`rmdir`); it
never follows symlinks, never recurses into a directory it did not create, and refuses entries outside `$HOME`
and `$XDG_RUNTIME_DIR`, except the debug flag in a Steam root that a home Steam path leads to (for example
`~/.local/share/Steam` linked to an SD card, where hostd records the flag at the resolved path; `bathys
doctor`'s install check accepts that entry too). It also removes `$XDG_DATA_HOME/bathysphere`,
`$XDG_STATE_HOME/bathysphere` and `$XDG_CACHE_HOME/bathysphere` (recursively, without following symlinks; kept
with `--keep-data`), the debug flag when Bathysphere created it, and the Home shortcut while Steam is stopped;
if Steam is running it prints how to remove the shortcut and exits 2. It never removes
`~/bathysphere-reports/`. `bathys-verify-clean` checks the same list, the debug flag included, and reports
kept data separately. The TUF catalog (§9.1–§9.3) is still built and tested in CI but is not required for goal
1.

## 10. Testing
- Rust: `cargo test --workspace`, after building runtime.wasm and media.wasm (the bathys-sandbox tests fail
  without them). Device-only parts behind traits with fakes (steamos-manager via a zbus test server on a private
  bus, including a relayed TdpLimit1 remote whose TdpLimitMin and TdpLimitMax are constant; gamescope atoms against Xvfb when
  present; CDP against headless Chromium with a fake Steam page titled `SharedJSContext` on `https://steamloopback.host`,
  a decoy page with the same title on another origin, a foreign 8080 listener and other CDP clients attached).
- CLI: `bathys` runs against the real hostd (`crates/bathys-hostd/tests/e2e_cli.rs`: a temporary `BATHYS_HOME`,
  the real sandbox and `runtime.wasm`, hostd's 1 s consent input delay; status, health, developer mode,
  `install --file` with pins and on a pseudo-terminal, a pending request answered with `consent answer`, update,
  rollback with a digest pin, `plugins settings`, uninstall `--purge`, safe mode across restarts and while hostd
  is stopped) and against a fake hostd that checks every message with bathys-proto (`crates/bathys-cli/tests/`),
  including the y/N and `--steps` prompts of `bathys doctor` on a pseudo-terminal. The CLI's Steam detection
  reads a fake proc tree in tests (`BATHYS_TEST_PROC_ROOT`), so no test starts a process other programs could
  take for Steam. `installer/test/run.sh` runs every installer case under bash and dash.
- Node: `npm test --workspaces` (node:test). Python: `python3 -m pytest tools installer/release`.
  `.github/workflows/ci.yml` runs on every pull request. Six parts run at once on separate machines, each after
  its own npm ci and build and the two wasm modules: `cargo fmt --check` with `cargo clippy --workspace
  --all-targets -D warnings`, `cargo test --workspace` in four parts, and `npm test --workspaces` with `node
  examples/scripts/check.mjs`. Other jobs run `python3 -m pytest tools installer/release` and the tests of the two
  separate Cargo workspaces (`tools/hw-conformance`, `packages/plugin-cli/wasm`). In CI the Chromium
  tests fail instead of skipping (`BATHYS_TEST_REQUIRE_CHROMIUM=1`), and so do the sandbox tests when bwrap,
  Landlock or strace cannot run (`BATHYS_TEST_REQUIRE_SANDBOX=1`); the overlay's Xvfb tests need xdotool, xwd, xprop, ImageMagick and
  libxkbcommon-x11.
- End-to-end (`tests/e2e/`): build runtime.wasm, start hostd with `BATHYS_HOME=tmp`, create a local TUF catalog with
  `bathys-catalog`, install an example plugin from it and one as a developer-mode local package, open its panel over the API,
  click, see the tree change; run the web UI in headless Chromium; run Home and the overlay under Xvfb and screenshot; inject
  the shim into a fake Steam page over CDP (Runtime.addBinding transport) and mount L3 points from a test anchor pack.
- Contract test: every method and store member in `plugin-callable.json` is in `contract.json` (methods), matches the §7.2
  read-only name rule (Phase D: or is a write or registration of its `kind`), has a valid §3.3 `permission`, and matches none of the never-list; the shim's `host-internal.json`
  equals the §7.2 host-internal list. A CI check refuses keys of bathys-proto's launch-variable list on the §3.2
  denylist.
- Launch options: hostd's parser and rewriter against `schemas/fixtures/launch-options/`.
- Hardware (Phase H): fakes for power-profiles-daemon, logind and the Hw1 provider on a private bus; lease, confirm,
  rules-engine, read-back and override tests. `tools/hw-conformance/` runs a provider binary with `--sysfs-root <dir>`
  and `--bus <address>` against fake sysfs trees that emulate kernel semantics (RAPL truncation and 0 W, MMIO writes
  that succeed but do not take, EACCES locks, xe EINVAL outside [rpn, rp0] and EAGAIN, oxpec ranges, SoC-slider hex
  and EINVAL, platform-profile enums; AC changes rewrite `online` in place) and checks: out-of-range and huge
  values; authorization (wrong uid, uid 0,
  remote, inactive and greeter sessions); per-interface remote names claimed only while the knob works; read-back
  failure; AC and resume re-assertion; drift stop after two overrides; lease release on disconnect; fan revert on
  temperature, unreadable sensor, sleep, SIGTERM and watchdog; `ExecStopPost` safe state; `Busy` while a co-writer
  runs; `MaxChargeLevel = -1` → 100; that the exported objects match `schemas/hw1.xml`. It fuzzes the provider's
  D-Bus and TOML parsers; CI checks that every compiled bound is inside its kind's hard limits and cites a source,
  and that every grant line names an allowed attribute. Nothing in it needs root: a uid-0 caller comes from an
  unprivileged user namespace (`unshare`, `setpriv`) that also runs the private bus, and a wrong-uid caller from the
  fake logind's session table. hostd talks only to providers that pass it at an `ApiVersion` hostd knows.
- Sandbox: `--selftest escape` covers every syscall of the §5.1 never-list and the fd closing; a test measures the RSS of
  an idle and a busy plugin against `MemoryMax`; media.wasm framing tests in `crates/bathys-media`.
- Steam restart rule test against a fake tracker file, a fake `steam-launcher.service`, a fake Steam uptime and a fake
  running game; crash-breaker and safe-mode tests against a fake target that reloads after injection, a fake
  Steam uptime and a DevTools listener that goes away (Steam exiting).
- richText and delivered trees: the sanitiser and every renderer against `schemas/fixtures/richtext/` (`doc`
  shapes validated with `schemas/richtext-doc.schema.json`), and `validate_delivered` and every renderer
  against `schemas/fixtures/ui-trees/delivered/` and `delivered-invalid/` (§6.4); media.wasm fuzzed with
  malformed images (no trap escapes the sandbox, 2 s bound holds, no state crosses images).
- Device tests: the checklist (`schemas/tester-checklist.schema.json`, `bathys-tester-checklist/1`) is the source of truth. CI
  validates it and the doctor report schema (`bathys-doctor-report/1`), and every probe has a fake. Phase D's first
  device test is `docs/device-test.md`: a release of the release workflow (§9.4) and the EnhancedGV fork's own
  release, on Bazzite, then SteamOS and CachyOS, for what no CI run can check (the root helper under a real
  systemd, the L3 points in Steam, the §10.2 budgets, and with the release's test plugin a route page, Steam's side
  menus closing, `Navigation.NavigateBack`, a Steam event and a Steam write), ending with `bathys doctor --logs`
  (§10.1).

### 10.1 Device probe kits and doctor report
Three staged kits and an `overlay` profile, each a filter over the checklist:
- **Kit v0** (now, before any Bathysphere binary exists, about 10 minutes): `tools/device-probe/bathys-probe.sh`, a
  read-only POSIX sh script run as `bash bathys-probe.sh`, with no binaries and no downloads. It is published with
  its SHA-256 next to the §9.4
  `SHA256SUMS`; testers compare it with the value sent over a separate channel before running it. It reads os-release, uname,
  `/sys/kernel/security/lsm`, the Landlock ABI (python3 ctypes, syscall 444), the userns sysctls, one bwrap run of
  `/usr/bin/true`, the gamescope, `steam-launcher` and `steamos-manager` user units, the DISPLAY and
  GAMESCOPE_WAYLAND_DISPLAY keys of `%t/gamescope-environment`, a `busctl --user introspect` of steamos-manager, the
  8080 listener (`ss -ltn`), Decky presence and a bundler marker in `steamui`; for Phase H: logind `seat0` ActiveSession
  and that session's User, Remote, Class, State and Type, and `User.Display`; `id`; xe `rpn/rpe/rpa/rp0_freq`;
  platform-profile handler names; `intel_pstate/status` and `energy_performance_available_preferences`; `smt/control`;
  SoC-slider parameters; `oxp_ec` presence; the modes and groups of the RAPL, xe, cpufreq, battery and fan files; a
  `busctl --system introspect` of power-profiles-daemon; thermald, tuned and intel_lpmd unit states. It changes no
  setting, restarts nothing and writes only its report.
- **Kit v1** (after M1, about 30 minutes): install from the pre-release tarball (§9.4), Home shortcut and D-pad check,
  "open Home while a game runs", the on-screen keyboard from a Home text field, sample plugins, `bathys doctor --profile
  v1` (the automatic subset), uninstall and `bathys-verify-clean`. Its automatic checks include the plugin scope's
  `MemoryMax` (`bathys-sandbox --selftest alloc=<MemoryMax + 16 MiB>` under a per-run token, in a scope with a plugin
  sandbox's limits and a linear-memory cap above them, passes when the sandbox is killed or exits 5, and
  `IsolationReport.cgroup` is recorded) and the media worker's time for a 1080p and a 4K JPEG under its scope (three
  timed requests each), from which the §5.1 decode budget is set. An automatic item no probe of the kit covers yet is
  `skip` with "not probed automatically in this kit". Key-echo checks use the Key test screen of Home's `--tester` mode
  (§8.3). No L2 or L3, and nothing that needs the overlay: its checks (chord, input, gamescope's interactive-overlay rule,
  show/hide cycles, toasts, the HUD, renderer cost) are the `overlay` profile, run once the overlay has a trigger (§8.4).
  Hardware writes only as read, set, read back and restore within 5 s, in hostd's `doctor.run` (the doctor itself only
  reads). On the owner's device only: Hw1 provider checks (grant file set, `RemoteInterfaces`, set, read back and restore
  within 5 s per knob, AC plug cycle, suspend and resume).
- **Kit v2** (after M3, opt-in, about 20 minutes): L2 and L3 checks (flag, injection next to other CDP clients, game-page
  slot, Quick Access tab, media), consent per item, at most 3 Steam restarts, each under the §4 restart rule; the
  debug flag is removed afterwards if the kit created it.
- **Goal-1 sign-off**: kits v1 and v2 with the release tarball on the stock Deck and on the OXP3 (checklist items
  `SO1`–`SO12`): every Home screen reached and left by D-pad; EnhancedGV installed through its consent screen;
  remote images, rich text and `@steam-media` progressive and DASH playback in Home; Home's resident memory; Copy,
  live sensors, and Restart Steam or Home's refusal; on the OXP3 (owner) hostd's `e2e_daemon` test with the
  release's static hostd and the Hw1 provider checks; with L2 and L3 on, the Quick Access tab and game-page section
  and their fallback while paused, and the shim facts of that Steam build. Then `uninstall.sh` and
  `bathys-verify-clean`. The owner reads one report by hand before the friend sends one.
- Never on a tester's device: the steamos-manager RootManager probe (owner's device only), EVIOCGRAB or hidraw access,
  a Vulkan layer, L3 crash or coexistence stress tests, account-wide chord changes, creating
  `~/.config/inhibit-short-session-tracker`.
- Doctor report: `bathys doctor --report` (kit v0 in reduced form) writes
  `~/bathysphere-reports/bathys-report-<kit version>-<profile>-<UTC time>-<6 hex>.tar.gz` (≤ 25 MiB) holding `report.json`
  with schema id `bathys-doctor-report/1` (`schemas/doctor-report.schema.json`), plus `summary.txt`, `consent.json`, logs
  and measurements. `report.json`: `{schema, kit: {version, commit}, tester: {profile, alias}, consent: {<flag>: bool},
  device: {dmi: {vendor, product, board}, os: {id, versionId, buildId, variantId}, kernel, packages: {<name>: version},
  steam: {clientBuild, bundler}, decky: bool, display: {width, height}}, runs: [{id, mode}], results: [{id, run, status,
  expected, observed, data, ms}], answers: [{step, answer, note, at}], measurements: [{id, file, p50, p95, p99, unit}]}`;
  `kit.commit` is the first 12 hex digits of the source commit the binaries were built from (`null` for kit v0 or a
  build without one), kept by the privacy pass. `status` ∈ `pass`, `fail`, `warn`, `skip`, `na`, `error`, `excluded`;
  an item whose question has no answer on this system is `na` with the reason (the logind check without a system bus
  or logind). The archive never contains a SteamID64, account or persona names, the user name (paths become `~`), the
  hostname, machine-id, boot id, serials, UUIDs, MAC or IP addresses other than 127.0.0.1 and 0.0.0.0 (a dotted
  four-part number is a version, not an IPv4 address, when its key is `version`, `versionId`, `buildId`, `clientBuild`
  or `kernel`, it is a value under `device.packages`, or in a text file the label before the line's first colon ends
  in one of those words; a number in 10/8, 100.64/10, 169.254/16, 172.16/12 or 192.168/16 is always redacted),
  game names or appids (unless the tester turns on `includeGameNames`), tokens, or a
  screenshot the tester did not approve. Nothing is uploaded; the tester sends it by hand over a private channel.
- Logs: `bathys doctor --logs` prints, after the summary (in `--json` as `logs`), the logs a device report needs,
  through the archive's redaction: hostd's `health` without `focusAppid`, the last 200 lines of hostd's log, the
  last 100 of each plugin's log only with `includeGameNames` (a plugin's log can name the games you opened), and
  this boot's journal of `bathysphere-hostd.service` (50 lines) and of the root helper's two units (100 lines;
  `journalctl --system`, which shows them to members of `wheel`, `adm` or `systemd-journal`). A line the privacy
  check still flags is left out. It is the text a tester pastes back (`docs/device-test.md`).

### 10.2 Budgets and compatibility (Phase D)
Each compatibility layer has a latency budget. `tests/budgets/` measures them in CI on the
pinned CPython (§5.5), inside the §5.1 sandboxes with the device's scope limits (`CPUQuota=50%` included), on real
panels of the corpus below: `tests/budgets/panels.json`, pinned with the corpus commit, names the 8 running plugins
with the largest first panel trees (by node count) and 8 more drawn with a fixed seed from the other running
plugins. A budget takes 50 samples after 5 warm-ups (cold start 10 after 2; events at least 200 ms apart),
and its test fails when a value is over the limit. A Phase D device kit runs the same set on an ONEXPLAYER 3
(CachyOS) and a Steam Deck (SteamOS).

| Budget | From → to | Limit |
|---|---|---|
| Panel open | hostd receives `surface.open` for a running plugin → sends its result (the first tree) | ≤ 150 ms |
| Cold start | hostd spawns a stopped plugin's sandboxes → its first tree is delivered and its backend is `ready` | ≤ 500 ms |
| Frontend → backend call | the runtime sends `backend.call` for a method that returns at once → gets its result | p95 ≤ 10 ms |
| Re-render | hostd receives a `ui.event` whose handler changes state → delivers the next tree | p95 ≤ 50 ms |
| Idle memory | summed PSS of the plugin's processes (sandboxes, bwrap, interpreter), 3 s after its first tree with one surface open | ≤ 40 MiB |

Panel open and cold start hold for every sample. In CI, panel open ends when hostd sends the first tree; on the
device kit, when the renderer has drawn it. Budgets for `steam.call` and the L3 points are measured first, then set from those measurements.
Panel open and re-render also hold for element trees (§6.8), on the same panels with `format: "elements"`. The
device kit also measures, for element trees, the largest tree EnhancedGV's game-page section pushes (a game with a
full gallery, news, reviews and patch notes) and the first tree of every panel above, shim-l3's time from a tree's
arrival to its paint, and whether 4 trees/s to shim-l3 lags focus highlights a plugin keeps in React state; §6.8's
tree limits and that budget are then set from those measurements.

Compatibility: `tools/decky-compat` takes every plugin of Decky's plugin database at a pinned
commit, makes a fork of it that adds only the generated manifest (§9.3), runs it in the sandbox and smoke-tests
it. It records in `tools/decky-compat/results.json`, committed with each change that moves it, two shares: the
plugins that run unchanged (the frontend draws its first tree without an error card and the backend is `ready`,
with no crash), and the features that work unchanged (the frontend components and API calls and the backend
methods the porting report counts, each mapped by the host and, where the smoke run reaches it, answered
without `ENOTSUP`, `EPERM` or a crash); it reports separately the mapped features the smoke run did not reach. A
change made for porting names the plugins it unblocks and both shares before and after.

## 11. Hardware (Phase H)

### 11.1 Trust
hostd runs as the user. Every privileged hardware write happens in a backend the distro ships (steamos-manager,
power-profiles-daemon) or in a Hw1 provider (§11.5) that the user installs as a system package. A provider runs as a
dedicated non-root system user, because polkit authorizes uid 0 for every action and systemd treats a uid-0 sender as
privileged, so a uid-0 daemon with a system-bus connection is root whatever its sandbox. The kernel's file permissions
on the sysfs files the provider's package grants are its boundary. Bounds must be safe even when any process of the
active user calls them at the maximum rate: consent and confirms (§4) are not a boundary against same-uid processes,
which can call a backend directly.

### 11.2 Backends and knobs
For each knob hostd uses the first backend present, in this order: steamos-manager local, steamos-manager relayed
remote, power-profiles-daemon or tuned-ppd, Hw1.

| Knob | Backend, in order | Owner | Permission | Host confirm (§4) |
|---|---|---|---|---|
| `tdp` | steamos-manager `TdpLimit1` (local, else remote) | Steam | system.performance | – |
| `gpu` | steamos-manager `GpuPerformanceLevel1` | Steam | system.performance | – |
| `gpuPowerProfile` | steamos-manager `GpuPowerProfile1` | Steam | system.performance | – |
| `profile` | steamos-manager `PerformanceProfile1` | Steam | system.performance | – |
| `cpuBoost` | steamos-manager `CpuBoost1` | Steam | system.performance | – |
| `chargeLimit` | steamos-manager `BatteryChargeLimit1` | Steam | system.battery | first limit below 80 |
| `governor` | steamos-manager `CpuScaling1` | lease | system.performance | – |
| `energy` | power-profiles-daemon or tuned-ppd holds | lease | system.performance | – |
| `boost` | Hw1 `PowerLimits1` | lease | system.performance | – |
| `epp` | Hw1 `CpuEnergy1`, only while nothing owns `org.freedesktop.UPower.PowerProfiles` | lease | system.power.advanced | – |
| `cpuLimits` | Hw1 `CpuLimits1` | lease | system.power.advanced | – |
| `socBalance` | Hw1 `SocBalance1` | lease | system.power.advanced | – |
| `gpuRange` | Hw1 `GpuRange1` (the range used while the GPU level is `auto`) | lease | system.power.advanced | – |
| `fan` | steamos-manager `FanControl1` (default mode `os`), else Hw1 `FanMode1` | lease | system.fan | first non-default mode |
| `chargeBehaviour` | Hw1 `BatteryChargeBehaviour1` | lease | system.battery | first non-`auto` value |
| `packagePower` (read only) | Hw1 `PackagePower1` | – | system.power.advanced | – |

hostd re-resolves backends at start, on every `NameOwnerChanged` of a backend name and before each write; it
introspects and never caches values. An absent backend → `ENOTSUP` with a health reason ("provider not installed",
"power-profiles-daemon owns EPP", "kernel 7.4 needed", "unrecognised provider"). A knob steamos-manager serves locally is
never routed to a provider. hostd's calls:
- steamos-manager, session bus, `/com/steampowered/SteamOSManager1`: get and set `TdpLimit1.TdpLimit`
  (`TdpLimitMin` and `TdpLimitMax` read), `GpuPerformanceLevel1.GpuPerformanceLevel` then `ManualGpuClock`,
  `GpuPowerProfile1.GpuPowerProfile`, `PerformanceProfile1.PerformanceProfile`,
  `BatteryChargeLimit1.MaxChargeLevel` (−1 only on a Steam Deck), `CpuBoost1.CpuBoostState`,
  `CpuScaling1.CpuScalingGovernor`, `FanControl1.FanControlState` (whose default mode is `os`); read only
  `RemoteInterface1.RemoteInterfaces` and `Manager2.DeviceModel`. Its setters return before they write, so
  hostd polls the property for up to 1 s and never retries in a loop.
- power-profiles-daemon or tuned-ppd, system bus, `org.freedesktop.UPower.PowerProfiles`: read `ActiveProfile`,
  `Profiles`, `PerformanceDegraded` and `ActiveProfileHolds`; `HoldProfile(s profile, s reason, s application_id) → u`
  and `ReleaseProfile(u)`. Holds end when hostd's bus name vanishes. hostd never sets `ActiveProfile` for a plugin.
- logind, system bus: `PrepareForSleep`, `seat0.ActiveSession` and `User.Display` (reads, for health and triggers).
- BlueZ, system bus, `org.bluez`: `ObjectManager.GetManagedObjects` at `/`, `Adapter1.Powered` (read and set) and
  `Device1.Connect` and `Disconnect` of paired devices (§5.3 `system.bluetooth.*`); never pairing, discovery,
  `Trusted`, `Blocked`, `RemoveDevice` or an agent.
- the Hw1 provider: §11.5.

hostd calls no other hardware or privileged interface: never steamos-manager's system-bus API, `Storage1`,
`FactoryReset1`, `UpdateBios1`, `UpdateDock1`, `SessionManagement1` or `Wifi*`, never PowerStation, hhd,
asusd, LACT, scx_loader, intel_lpmd, PackageKit or the systemd system manager; it never writes sysfs and never
proxies D-Bus or sysfs generically. Co-writers come from the §5.3 conflict table; health reports PowerStation
and hhd as daemons that accept unauthenticated writes. A co-writer of a knob removes that knob (it is
unavailable with the co-writer named) and makes the provider release the knob's remote name. A knob a
steamos-manager remote serves has the backend `steamos-manager-remote:<bus name>`, or
`steamos-manager-remote:unknown.remote` when steamos-manager does not name the remote.

### 11.3 Bounds
- Hard limits, compiled per knob kind in the provider and in hostd: RAPL 3,000–60,000 mW and at least one power
  unit; charge threshold 20–100 %; fan duty 80–255; `max_perf_pct` ≥ 30.
- The session envelope is a compiled DMI device entry intersected with kernel and firmware ranges, each bound citing its
  source. An admin envelope comes only from a root-owned file in `/etc` (for `oxp3-hw`, `/etc/oxp3-hw/limits.toml`),
  which may narrow anything and raise only an AC-only sustained limit, up to the entry's compiled admin cap.
- Bounds never come from current register values, `constraint_N_max_power_uw`, the network, the caller or the catalog.
- hostd keeps an independent DMI-keyed table (bathys-system) and uses the intersection with the provider's `Describe`;
  a provider range wider than hostd's makes health warn, and hostd uses its own. Out of range is an error, never
  clamped: `InvalidArgs` at the provider, `EINVAL` at hostd, nothing written.

### 11.4 Steam's const ranges
`TdpLimitMin` and `TdpLimitMax` are constant (steamos-manager marks them so). A provider publishes the battery envelope;
with an admin AC limit it publishes that limit, holds the target, applies min(target, battery maximum) while on battery,
reports `capped-battery` and re-applies the target on AC. hostd then reports `effective` and `capped: "battery"`.

### 11.5 Hw1
`schemas/hw1.xml` (MIT) is the interface. Bus name `io.github.featherwolf.Bathysphere.Hw1` (only the provider's system
user may own it, so there is one provider per machine), object `/io/github/featherwolf/Bathysphere/Hw1`, interfaces
`io.github.featherwolf.Bathysphere.Hw1.` + `Provider1`, `PowerLimits1`, `CpuEnergy1`, `CpuLimits1`, `SocBalance1`,
`GpuRange1`, `FanMode1`, `BatteryChargeBehaviour1` and `PackagePower1`, with the properties, methods, signal, reasons
and errors of that file. Values are integers in W, MHz, percent or mW, or members of an enumerated set; no paths,
floats or free strings in arguments. Setters are methods (one call per atomic change, carrying its caller for leases);
state is in properties. Every setter, `Release`, `TakeControl` and `Sample` is authorized (§11.7); other reads are open.

- `Provider1`: `ApiVersion` (const; 1 for this specification), `ProviderName`, `ProviderVersion` (semver), `DeviceId`,
  `Knobs` (the §11.2 knob ids available now); `Describe(s knob) → a{sv}` (bounds, values, default, held and read-back
  value, lease holder, `overridden`, `available` and `reason`, cited `source`, `persistence`); `Release(as)` writes the
  default (the device entry's compiled default, or the boot snapshot where the entry has none) of the caller's leased
  knobs that are not `overridden` and always drops the lease (an empty list means all of them); `TakeControl(as)`
  clears `overridden` and applies the held value once; signal `Changed(s knob, s reason)` with reason `set`,
  `released`, `reasserted-ac`, `reasserted-resume`, `overridden`, `reverted-temperature`, `reverted-sensor`,
  `reverted-sleep`, `reverted-disconnect`, `reverted-stop`, `capped-battery`, `raised-with-sustained`, `available` or
  `unavailable`.
- A setter on a leased knob takes or refreshes that knob's lease for the caller's unique bus name (setting the knob
  to its default ends the lease instead); another connection's setter then fails with `Error.Busy` naming the
  holder. A lease ends on `Release` or when the holder's name vanishes; the provider then restores the knob's
  default (`released`, `reverted-disconnect`). Steam-owned knobs served through the remotes (`tdp`, `gpu`,
  `gpuPowerProfile`, `chargeLimit`) have no provider lease.
- Versioning: hostd uses a provider only when it knows its `ApiVersion`, its `ProviderName` and `ProviderVersion` are
  not revoked (§4), and hostd's own table has an entry for this device whose id equals `DeviceId`; otherwise provider
  state is `unrecognised` or `revoked` and every Hw1 knob is `ENOTSUP`. Additions that every client of the same
  `ApiVersion` can ignore (a new interface, property, `Describe` key or `Changed` reason) keep the version; clients
  ignore unknown keys and treat an unknown reason as `set`. An incompatible change to one interface ships as the next
  interface name (`PowerLimits2`) beside the old one; a change to authorization, leases or safety rules raises
  `ApiVersion`.

| D-Bus error | hostd code | Meaning |
|---|---|---|
| `org.freedesktop.DBus.Error.InvalidArgs` | `EINVAL` | out of range, unknown key or knob; nothing written |
| `org.freedesktop.DBus.Error.AccessDenied` | `EBUSY` "session not active" | the caller failed the seat0 check |
| `org.freedesktop.DBus.Error.LimitsExceeded` | `ERATE` | more than 20 calls/s from one sender |
| `io.github.featherwolf.Bathysphere.Hw1.Error.Busy` | `EBUSY` | message names the co-writer, lease holder or condition |
| `io.github.featherwolf.Bathysphere.Hw1.Error.NotApplied` | `EBUSY` "not applied" | read-back mismatch; message `<knob>=<observed value>` |
| `io.github.featherwolf.Bathysphere.Hw1.Error.Locked` | `EBUSY` | RAPL `EACCES`; skipped for the rest of the boot |
| `io.github.featherwolf.Bathysphere.Hw1.Error.NotSupported` | `ENOTSUP` | not available on this device now; message is the `Describe` reason |
| `io.github.featherwolf.Bathysphere.Hw1.Error.Disabled` | `ENOTSUP` | the provider's kill switch exists |
| any other error | `EINTERNAL` | |

Error names for a call with the wrong signature are not part of the contract.

### 11.6 steamos-manager remotes
A provider fills only gaps. For each remote it serves it claims `io.github.featherwolf.Bathysphere.Hw1.<Interface>` only
while that knob works, with one `remotes.d` section per interface pointing at
`/io/github/featherwolf/Bathysphere/Hw1/SteamOSManager` (steamos-manager registers a remote when its name gets an owner
and drops it when the name goes, and a remote never overrides a local implementation):

| Remote | Bus name | Claimed while | Rules |
|---|---|---|---|
| `TdpLimit1` | `io.github.featherwolf.Bathysphere.Hw1.TdpLimit1` | both package zones have writable long_term and short_term constraints | `TdpLimit` u W; `TdpLimitMin` and `TdpLimitMax` constant (§11.4); an equal value only re-checks the zones; a value above the effective PL2 raises PL2 first (`raised-with-sustained`) |
| `GpuPerformanceLevel1` | `io.github.featherwolf.Bathysphere.Hw1.GpuPerformanceLevel1` | the render GT's `min_freq` and `max_freq` are writable | levels `auto` and `manual`; `manual` pins min = max = `ManualGpuClock` in [rpn, rp0]; `auto` writes the `GpuRange1` range (by default the boot range rpn..rp0) |
| `GpuPowerProfile1` | `io.github.featherwolf.Bathysphere.Hw1.GpuPowerProfile1` | `freq0/power_profile` is writable | profiles `base` and `power_saving` |
| `BatteryChargeLimit1` | `io.github.featherwolf.Bathysphere.Hw1.BatteryChargeLimit1` | the charge threshold is writable | `MaxChargeLevel` −1 → 100, else in [`SuggestedMinimumLimit`, 100] |

Remote property sets are authorized like Hw1 setters; steamos-manager's user daemon makes them as the session uid. A
refused remote set answers with the table's freedesktop error where there is one, else
`org.freedesktop.DBus.Error.Failed` with the message `<Hw1 error name>: <message>`. A co-writer appearing makes the provider drop that knob and release its remote name. A
steamos-manager device file in a provider package may hold only `[[device]]`, `[tdp_limit] method = "remote_interface"`
and `[inputplumber]` (keeping the keyboard and mouse targets), and no path-bearing fields; a provider package conflicts
with any other package that ships a device file or TDP remote for the same device.

### 11.7 Provider requirements
A provider hostd recognises:
- runs as a dedicated non-root system user with write access only to the files a DMI-gated udev rule and its own
  tmpfiles grant list (applied only by its own unit) give its group, both limited to named attributes; a missing grant
  makes that knob unavailable (fails closed);
- authorizes every setter, `Release`, `TakeControl`, remote property set and `Sample` by the caller's bus
  `UnixUserID`: refuses uid 0, and requires it to equal the User of logind seat0's ActiveSession with Remote false,
  Class `user` and State `active`, checked on every call and never cached; never trusts PIDs, executable paths or
  cgroups for authorization; commits at most 2 writes/s per knob (bursts are coalesced to the newest value) and
  answers at most 20 calls/s per sender;
- exports nothing without an exact match of all four DMI fields (`sys_vendor`, `product_name`, `board_vendor`,
  `board_name`), which its unit checks before the grants apply; has no generic mode;
- resolves paths by name once (the lowest-numbered package zone of each type), writes with `O_NOFOLLOW` once in
  ASCII and reads back (RAPL 250 mW, GPU 25 MHz, caps 100 MHz, fan duty ±2, others exact; where the enable value
  does not tell fan modes apart, the mode is read from the duty: oxpec reports `pwm1_enable` 0 only at exactly 255,
  so full speed is `pwm1` ≥ 253 in manual mode; a mismatch is `NotApplied`, with no rollback because every accepted
  value is safe);
- writes both RAPL package zones (MMIO before MSR), PL2 before PL1 when raising and PL1 before PL2 when lowering, keeps
  PL2 ≥ PL1 against the values the zone reports, not the values written (firmware can accept a write without taking
  it: PL1 is raised only up to the zone's observed PL2, PL2 is lowered only down to its observed PL1, and each zone is
  checked after its writes; a step that would leave PL1 above PL2 is `NotApplied`); derives no bound from register
  values (with no TDP set, a boost derived from a register PL1 above the boost envelope is `NotApplied`
  `tdp=<observed W>`), and never writes PL4, `time_window_*`, `enabled`, other zones, the media GT, `scaling_min_freq`,
  `no_turbo`, `intel_pstate/status`, SMT or CPU-online files, debugfs, efivarfs, `/dev/port`, `/dev/mem`, MSR, SMU,
  `acpi_call` or PCI;
- returns `Busy` instead of writing a knob power-profiles-daemon, tuned, hhd or PowerStation also writes, and never
  fights a lower value from thermald (it attributes the override);
- re-asserts held targets after AC changes (the `online` attribute polled at least every 2 s; 2 s debounce, 20 s
  grace) and resume (+3 s, verified at +10 s) and, outside those windows, stops after two consecutive mismatches with
  `overridden` until `TakeControl` or a new set from the lease holder; GPU limits are not drift-polled;
- ties non-default fan and charge-behaviour states to the caller's bus name; returns the fan to its default on ≥ 90 °C
  or an unreadable package sensor (checked every 1 s; `quiet` then refused for 600 s) and on sleep (holding a logind
  delay inhibitor while non-default; between `PrepareForSleep(true)` and `(false)` only the default fan mode is
  accepted, else `Busy` `sleep`), and both to their defaults on owner loss, crash (`ExecStopPost`), hang (a
  watchdog fed only by its safety task) and at start (a non-default state nobody holds, left by a kill before
  `ExecStopPost` or kept by the EC, is reset once the provider owns its main name);
- acts only on signals from the current owner of the sending service (`PrepareForSleep` from the owner of
  `org.freedesktop.login1`, `NameOwnerChanged` from `org.freedesktop.DBus`): any local process can send a unicast
  signal, and a match rule on a well-known sender name does not filter it;
- never lets open reads delay the safety task or the watchdog: unauthorized property reads go through a bounded gate
  (one at a time, or equivalent) and never hold the lock the safety task needs while reading slow EC-backed files;
- persists only a charge threshold at or above its minimum; everything else is volatile or lease-bound;
- writes one journal line per write (uid, knob, old value, new value, read-back);
- restores every leased knob on SIGTERM and on the kill switch;
- has no network, exec, home access, fetched data or self-update; honours `/etc/<provider>/disabled` (setters
  return `Disabled`; it restores safe state and exits); SIGTERM and the kill switch restore every leased knob;
- publishes `ProviderName`, `ProviderVersion` and `ApiVersion`; passes `tools/hw-conformance` (§10).

Kernel grants. Device-class files are granted by a udev rule that matches the exact DMI board vendor and name on
`add` events (and `change` for the battery, whose extension may appear later) and runs only `chgrp <group>` and
`chmod`; non-device kobjects (cpufreq policies, `intel_pstate`, module parameters, xe `freq0`), which raise no usable
uevent, are granted by `z` lines of a tmpfiles file that only the provider's own unit applies (`ExecStartPre=+`, so
the unit's DMI condition gates it). Grants are group-write `0664` (read-only `0440` for `energy_uj`), owner root.
These attributes, and only these, may be granted:

| Where | Attributes |
|---|---|
| powercap package zones `intel-rapl:N` and `intel-rapl-mmio:N` named `package-*`, constraints named `long_term` and `short_term` only | `constraint_0_power_limit_uw`, `constraint_1_power_limit_uw`; `energy_uj` read-only, on `intel-rapl:N` |
| hwmon of the device's EC driver (`oxp_ec`) | `pwm1_enable`, `pwm1` |
| the platform-profile handler named `SoC Power Slider` | `profile` |
| the `Battery` power supply | `charge_control_end_threshold`, `charge_behaviour` |
| `/sys/devices/system/cpu/cpufreq/policy*` | `energy_performance_preference`, `scaling_max_freq` |
| `/sys/devices/system/cpu/intel_pstate` | `max_perf_pct`, `min_perf_pct` |
| `/sys/module/processor_thermal_soc_slider/parameters` | `slider_balance`, `slider_offset` |
| the render GT `tile0/gt0/freq0` of each xe card | `min_freq`, `max_freq`, `power_profile` |

Never granted: `intel_pstate/no_turbo` (steamos-manager's `CpuBoost1` owns it) and `status`, `scaling_min_freq`,
`smt/control`, CPU online files, PL4, `time_window*`, `enabled`, the psys, core, uncore and dram zones, the media GT,
`/sys/firmware/acpi/platform_profile`, debugfs, efivarfs, `/dev/port`, `/dev/mem`, MSR, SMU, `acpi_call` and PCI. A
missing grant (timing, or files re-created by an `intel_pstate` mode switch) makes the write fail with `EACCES` and
the knob unavailable with reason `grants`; a provider restart re-applies the tmpfiles grants.

### 11.8 hostd rules
Leases, confirms and the indicator as §4. Rules (§5.3 `system.profiles`, stored in `state/hardware.json`) are
applied on app started and stopped (the most recent running app), `power.ac` (2 s debounce), a `batteryBelow`
crossing (2-point hysteresis), resume (+3 s), hostd start in Game Mode, and rule, lease or Take control
changes; the sandbox need not run. Precedence: app and batteryBelow, app and power, app, batteryBelow, power,
the rule with an empty `when`; within a class the lowest `batteryBelow` wins, then a rule that names `power`,
then declaration order. `batteryBelow` matches on AC too, and `cpuLimits.minPerfPct` is allowed only in a rule
with `power: "ac"` (else `EINVAL`), so it can win only on AC; while the power source reads battery (the 2 s
debounce after an unplug) its write is refused (`EBUSY`, listed in `active.failed`). A plugin whose stored
rules no longer pass `system.profiles.set` validation (the `minPerfPct` rule included) loses all of them at
load. Hardware state is a function of (rules, context): knobs the winning rule leaves out return to their
defaults; knobs a backend marks overridden are skipped until Take control. Rules may set only `boost`,
`energy`, `epp`, `cpuLimits`, `socBalance`, `gpuRange`, `fan` and `chargeBehaviour`. hostd never re-asserts a
value itself and never writes a Steam-owned knob automatically. Provider leases are tied to hostd's bus name,
so a hostd restart briefly returns them to their defaults (the safe direction) and hostd re-applies the rules
at start.

### 11.9 Never offered
From any backend or plugin: undervolt or curve optimiser, thermal-limit changes, PL4 and time windows, raw EC, port,
memory, MSR, SMU, ACPI-call or PCI access, CPU offlining, `inhibit-charge` and `force-discharge`, kernel arguments,
boot entries, firmware settings, package-file edits, setuid, unit masking. Root actions (§12) may do none of this
either; other admin work is a root action or a §3.2 instruction
card.

## 12. Root actions (Phase D)

A root action is a reviewed action type from the list Bathysphere ships, with parameters a plugin fixes in its
manifest (§3.2 `actions`); `bathys-helper` runs it as root after an administrator approved it. Plugin code never
runs as root, and hardware is never an action (§11).

- **Types**: `crates/bathys-helper/action-types.json` (`bathysphere.action-types/1`), compiled into the helper and
  hostd, gives each type its id; a host-written description with `{param}` placeholders; each parameter's rule
  (an enum, an integer range or an anchored regex); the fixed command it runs (`argv`, the program by absolute
  path, a parameter only ever a whole word); every path it reads, writes or executes (`paths`: each absolute path
  to `read`, `write` or `exec`, `argv[0]` an `exec` one); the service properties it relaxes (`relaxes`: a default
  property below other than `RuntimeMaxSec`, mapped to the value it runs with instead); and the Decky plugins it
  unblocks. Examples: restart a named systemd unit, write a reviewed sysfs value, install a
  package from the distribution's repositories. A type is added by review in this repository
  only if it touches nothing but root-owned paths, writes no §11 knob and nothing on the §11.9 list, is safe to run
  at any moment and repeatedly with any values its rules allow, and its command reads nothing a same-uid process or
  the network controls (a service it starts runs as the system configures it; a package type: only the
  distribution's signed repositories). No parameter value starts with `~` or `$`, and one containing `/` must be an
  absolute path that passes the path check below. hostd (at install), tools/review and the helper (before every
  run) check `params` against the type. The list holds `time.ntp-on` and `time.ntp-off` (DeckyClocker's network
  time). Starting `sshd` is not a reviewed action: decky-ssh's SSH switches are a genuine incompatibility (turn SSH
  on in Desktop Mode).
- **Running**: the frontend calls the broker method `actions.run {id} -> {code, stdout, stderr, truncated}` (no
  permission: `actions` is the grant), and a backend's matching process does the same (§5.5): at most once per
  10 s per action, every attempt counting, a prompt or a refusal too (`ERATE`), and one action per plugin at a time
  (`EBUSY`). hostd checks that the installed
  manifest declares the action and asks the helper, which checks the action against its own copy of the type
  (`ENOTSUP` "the root helper is out of date: sudo bash install-helper.sh" for a type it lacks or a sent SHA-256
  other than its own: hostd updates with each release, the helper only when that is run again, §9.4), then checks
  the program and every path the type names: each
  with every parent owned by root, not writable by group or others, and opened without following symlinks,
  else `EPERM` naming it (one name at a time with `openat` `O_NOFOLLOW`, a symlink refused; not `openat2`, which
  systemd fails with `ENOSYS` under the unit's `RestrictSUIDSGID=`). It runs the command as a transient system service
  (`systemd-run --wait --collect --expand-environment=no`, systemd 254 or later) as
  `env -i PATH=/usr/bin:/usr/sbin LANG=C.UTF-8 <argv>`, with stdin `/dev/null`, cwd `/`, no descriptor but 0–2,
  stdout and stderr to `StandardOutput=append:` and `StandardError=append:` files in the helper's runtime
  directory `/run/bathysphere-helper` (root, 0700), which the helper removes before the run and after reading them
  back (only a regular file of its own with no other link, without following a symlink), and cuts back to 64 KiB
  every 50 ms while the command runs, as `/run` is in memory; not `--pipe`, which hands the helper's pipes to
  systemd over the system bus, and Fedora's SELinux policy lets the bus refuse them. The run's properties are
  `ProtectHome=yes`, `PrivateTmp=yes`, `PrivateNetwork=yes`, `InaccessiblePaths=-/run/media -/media -/mnt
  -/dev/shm`, `NoNewPrivileges=yes`, `RestrictSUIDSGID=yes`, `ProtectKernelModules=yes`,
  `ProtectKernelTunables=yes` and `RuntimeMaxSec=300` (then the unit's whole cgroup is killed, and a command that
  fails after running that long is `ETIMEDOUT`); a type relaxes only what its work needs (a package type the
  network), then `InaccessiblePaths=-/run/bathysphere-helper`, which no type relaxes (systemd opens the output files
  before it builds the run's mount namespace). stdout and stderr come back cut at 64 KiB each (`truncated`), each
  followed by systemd-run's own. Without the helper → `ENOTSUP`.
- **Approval**: an approval belongs to the user who gives it, unless they choose everyone on this device. The helper
  runs an action only with the requester's own approval or everyone's, stored for (plugin id, action id, SHA-256:
  the lowercase hex SHA-256 of the compact JSON `{"params": <params>, "type": <the type's whole entry>}`, members
  sorted by name at every level); otherwise it answers `EPERM` "approval needed", and hostd shows the approval
  prompt in Home only (Home not open → `EBUSY` "approve in Bathysphere Home"). The prompt is a full-screen host
  frame no plugin tree can draw, with focus on "Don't allow" and input ignored for 1 s (§4): the host's heading
  "Allow an admin action?" (never the plugin's title), the plugin's name and id, then the §4.1 lines `source.local`
  (for a local package), `approval.admin` (the action's title and the type's description with its values, wrapped
  and never cut), `approval.password` over the password field and, on a device
  with more than one user account (`/etc/passwd` lists more than one uid from 1000 to 59999), `approval.everyone`, a
  choice left off by default. The password is typed only on Home's own on-screen keyboard, never Steam's; the field
  takes no paste; while the prompt is shown no text, paste or key reaches a plugin (a plugin text field being edited
  stops when it opens); Home keeps the password in a fixed-size buffer of at most 256 characters, zeroed when the
  prompt closes (the `dialog.answer` request that carries it to hostd is not), and "Allow" cannot be chosen while it
  is empty; hostd never logs or keeps it. hostd keeps the SHA-256 it sent first, and a change of the installed manifest
  deactivates the plugin, which closes the prompt. On "Allow", hostd sends the request again with the password, that SHA-256 (a
  password without one → `EINVAL`) and the `everyone` choice. The helper approves only for the uid of logind
  seat0's active local session, which must be the uid on the socket and in the `wheel` group (`sudo` where that is
  the administrator group; else `ENOTSUP` "only an admin can approve this"). It refuses an empty password
  (`EINVAL`) before PAM, then checks it with PAM service `bathysphere-helper`, whose file
  `/etc/pam.d/bathysphere-helper` is Bathysphere's own (`auth required pam_unix.so`, no `nullok`, and `account
  required pam_unix.so`, nothing else), and only then stores the approval and runs the action. A user without a
  password cannot approve, and PAM refuses them as it refuses a wrong password, so the prompt always shows
  `approval.no-password` under the field. "Don't allow" answers `actions.run` with `EPERM`, and so do later runs of
  that action, without a prompt, until its approvals are forgotten (`actions.forget`, Revoke on the plugin's page in
  Home), the plugin is deactivated (turned off and on, updated) or hostd restarts. A prompt that closes unanswered
  (Home goes away, the plugin stops) answers only that run with `EPERM`, and a wrong password answers that run with
  the helper's `EPERM`; the next run asks again. An approval covers that
  action at any time, also when another program running as a user it covers asks for it (§4 says so at consent).
  An approval does not expire: Home lists approvals with a one-press revoke, and uninstalling a plugin removes them.
- **Stored**: `/var/lib/bathysphere-helper/approvals.json` (root, 0600), written only by the helper, atomically:
  `{<owner>: {<plugin id>: {<action id>: {sha256, type, params, approvedAt}}}}`, the owner being the approving
  user's uid in decimal, or `everyone`. Nothing a same-uid process writes (`state.json`, a package, hostd's
  messages) can create an approval or change what an approved action touches.
- **Re-asked**: an action whose type or `params` changed (an update, or another package with the same ids) has no
  approval, so its next run asks again. hostd asks the helper to forget a plugin's approvals (no password needed)
  on uninstall, on a source switch without `keepData` (§4) and on a revocation, after the plugin stopped; when the
  helper cannot be reached (`EBUSY` "session not active" among others) the plugin stays in `state.json`'s
  `pendingForgets`, and its next `actions.run` forgets them first or is refused with the helper's error; the user removes one or all on the
  plugin's page in Home.
- **Logged**: the helper writes each `run` request to the journal as a JSON line: time, the requester's pid, uid,
  `/proc/<pid>/exe` and unit, the owner of the approval that allowed it, plugin, action, its SHA-256 (each `null`
  when unknown), whether a password came with it, the outcome (approved, refused, ran, failed), exit code and
  duration; never the password or the output. A run approved by its own request logs approved, then ran or failed.
  All but refusals (wrong passwords and lockouts among them) also go to `/var/lib/bathysphere-helper/runs.log`
  (root, 0600, 1 MiB with one rotation), so requests nobody approved cannot push runs out of it. `forget` writes a
  journal line saying who forgot what. hostd logs every `actions.run` at info level with the action id. Home shows
  each approval's last 20 runs, and a revocation notice lists the root actions the plugin ran.
- **Helper**: `bathys-helper` (`crates/bathys-helper`, GPL-2.0-or-later) is root-owned in
  `/var/lib/bathysphere-helper/` (§2; SteamOS's `/usr` is read-only and replaced by updates), started by
  `bathysphere-helper.socket` (`ListenStream=/run/bathysphere-helper.sock`, `SocketMode=0666`: open to every local
  uid, `Accept=no`, `WantedBy=sockets.target`), serves one request at a time and exits after 60 s idle, but not while
  it remembers a wrong password or a lockout. `bathysphere-helper.service` runs it as hardened as its work allows:
  `CapabilityBoundingSet=CAP_AUDIT_WRITE CAP_DAC_READ_SEARCH CAP_SYS_PTRACE` (PAM's audit record, `/etc/shadow`
  where it is mode 0, the requester's `/proc/<pid>/exe`; not `CAP_SYS_ADMIN`: systemd lets a bus caller start units
  by its uid, and uid 0 may),
  `NoNewPrivileges=yes`, `ProtectSystem=strict` with `ReadWritePaths=/var/lib/bathysphere-helper`,
  `RuntimeDirectory=bathysphere-helper` with `RuntimeDirectoryMode=0700` (the runs' output), `ProtectHome=yes`,
  `PrivateTmp=yes`, `PrivateDevices=yes`, `PrivateNetwork=yes`, `ProtectKernelTunables=yes`,
  `ProtectKernelModules=yes`, `ProtectKernelLogs=yes`, `ProtectControlGroups=yes`, `ProtectClock=yes`,
  `ProtectHostname=yes`, `RestrictAddressFamilies=AF_UNIX AF_NETLINK` (the system bus, systemd and the journal; the
  kernel's audit), `RestrictNamespaces=yes`, `RestrictRealtime=yes`, `RestrictSUIDSGID=yes`, `LockPersonality=yes`,
  `MemoryDenyWriteExecute=yes`, `SystemCallArchitectures=native`, `SystemCallFilter=@system-service`,
  `SystemCallErrorNumber=EPERM` and `UMask=0077`. None of it limits the actions, which run in units of their own
  (Running), so it contains the helper's mistakes, not the helper. It answers only the uid of logind seat0's active
  session (never uid 0; Remote false, Class `user`, State `active`, checked on every request before reading it, as
  in §11.7; else `EBUSY` "session not active"), reads nothing from the
  catalog, plugin packages or the user's files, and runs nothing but approved actions. It remembers each wrong
  password (`EPERM` "wrong password") for 15 minutes, in memory only; with 5 remembered it refuses approvals
  (`ERATE`) for 15 minutes or until the next boot, and a right password forgets them. It is installed, updated and
  removed apart, with root (`install-helper.sh`, `uninstall-helper.sh`, §9.4); an update stops a running helper.
- **Requests**: one per connection, a JSON line `{"op": "run"|"list"|"forget", "p": {…}}` of at most 64 KiB that
  arrives within 5 s, answered by one line `{"ok": true, "v": …}` or `{"ok": false, "e": {code, message}}` written
  within 10 s. A request that breaks these rules, §3.2's id rules or its type's parameter rules is `EINVAL`, and an
  approvals file the helper cannot read or write is `EINTERNAL`. `run {plugin, pluginName, local, sha256?, action,
  title, type, params, password?, everyone?}` works as above; `list {plugin?}` answers the requester's own
  approvals and everyone's, `[{plugin, action, everyone, sha256, type, params, approvedAt, runs: [{at, outcome,
  code?}]}]`, `runs` being the last 20 runs.log records of that plugin, action, owner and SHA-256; `forget {plugin,
  action?}` removes the requester's own approvals and everyone's, and needs no password.
- **hostd API** (joins §8.2 with its code): trusted ops `actions.list {plugin?} -> [{plugin, action, title, type,
  description, everyone, approvedAt, runs: [{at, outcome, code?}]}]` (at most 20 runs) and `actions.forget {plugin,
  action?} -> {}`; the `dialog.open` kind `action`, whose `prompt` holds the approval's §4.1 lines, sent only to Home
  connections and answered with `dialog.answer` `value` `{password, everyone}`, or `null` to decline.

## Changes in v1.1
Host API 1.1.0. What plugin authors and API clients see (the sections hold the rest):
- Conventions: byte units (KiB/MiB); limits in bytes count UTF-8 bytes and in chars scalar values (JavaScript
  counts with `[...s].length`); Unix-ms times; strict objects, and `null` only where a shape says so; "no control
  characters" by General_Category; printable-ASCII launch-option values and instruction commands and URLs; lone
  surrogates replaced; repeated member names refused.
- §0, §3.4: L1 is Home first; L2 over CDP; L3 anchor packs, no theme point; JSON robustness values; paused L3
  surfaces stay on L1.
- §3.1: manifest `main`; asset extensions enforced (no ReShade `fx`); 256-byte entry names; ambiguous archives
  refused; `main` UTF-8 without NUL.
- §3.2: fields `network` objects with `reason`/`when`, `media` with `@steam-media`, `events`, `launchOptions`
  (names from bathys-proto's launch-variable list; `values` full-match), `homeRead`, `envRead`, `userUnits`,
  `systemRead` (Phase H) and `contributes.instructions` (up to 24, with the admin and "Downloads or runs code"
  flags); `contributes.themes` refused; validation spelled out and run as wasm by `bathys-plugin validate`
  (look-alike rules for `name` and `authors`, deny lists with the suffix rule, `when` media gating,
  `permission.network-unused`); the consent fields; reserved names and the reserved host id.
- §3.3: twelve new permissions (four in Phase H); `system.performance` gains `cpuBoost` and `power.conflicts`;
  `steam.shim` limited to the plugin-callable allowlist with per-entry permissions; always-allowed methods listed;
  per-permission base layers; L2 declared for `gamePage.opened` and with L3; plain-words and rate notes; widening
  permissions; the not-in-v1.1 and never-offered lists.
- §4: lazy start only for manifest events; timers do not keep a sandbox running; the 10 s ready timeout and the
  64-event start queue; rollback to the newest older version; consent prompt contents, update rule, input delay
  and the local-package data choice; unattended CLI consent with a digest or SHA-256 pin; the openUrl sheet,
  debug-port notice and hardware confirms; crash card and crash breaker; Steam restart rule; `developerMode`
  relaxes no isolation; CLI `bathys consent list|answer|decline`, `bathys steam restart`, `bathys plugins
  settings`, `bathys l3 add`.
- §5.1: the seccomp never-list, Landlock and scope limits a plugin runs under; the 2 s runaway budget counted
  in CPU time on the wasm thread with a 10 s wall backstop, for plugins and the media worker; hostd's own CPU
  bound without a scope; the exec's exit codes and stderr lines; every plugin image re-encoded by the media
  worker (GIF included).
- §5.2: protocol violations listed; inline payload rule (768 KiB encoded); timer, log and tree limits;
  `steamLanguage`, BCP 47 `locale`, `init.memoryLimitMb`; `ENOENT` and `EBUSY`; the `modal` surface; surface
  instances and `inst`; ctx shapes and re-render on ctx change; invoke replies, error mapping and timeouts;
  the events table (`battery.changed.ac`, `power.ac`, `steam.apps.running`, `hardware.changed`);
  `events.subscribe` replaces the set; `URL` and `URLSearchParams`, no `Intl`; 128-level nesting; native
  buffers inside the memory limit (out-of-memory exit 5); `__bathys.api`; the 1,001st timer's `EQUOTA`;
  invokes queued before `ready`; runtime exit codes.
- §5.3: every result shape and error; new methods `plugin.asset.read`, `fs.home.*`, `fs.system.*`,
  `steam.apps.launchOptions.*`, `steam.gamefiles.*`, `system.sensors.read`, `system.cpuBoost.*`,
  `system.power.conflicts`, the Phase H hardware methods, `session.env.read`, `systemd.user.units`, `ui.confirm`,
  `ui.details`, `ui.modal.*`, `ui.openUrl`; `system.info` adds `board`, a per-plugin `bootId` and `ac`;
  `steam.apps.details` adds `isShortcut`, `compatTool` and `shortcut`; `fs.read` offset and length, atomic
  `fs.write` with `append`; 512 KiB caps; `steam.artwork.set` from a path; `net.fetch` `saveTo`; user activation
  for `ui.openUrl`, `clipboard.write` and `steam.apps.launch`, and the check order; per-method limits; one modal
  and one dialog per plugin; 16,384 `files/` entries; `system.fan.get` mode `manual`; toasts drawn for
  `durationMs`.
- §5.4: URL, port, method and header rules, decompression, `when` hosts, media hostnames, IP literals `EINVAL`
  and non-public names `ENET`, the release version in the User-Agent, 8 in flight, `saveTo`.
- §6: strict panel root, containers and unique keys; Phase A nodes and props (`code`, `callout`, `instructions`,
  `setting`, `tone`, `details`, collapsible sections, `focusStop`, `date`/`number` formatted by hostd,
  `actionLabel`, `actions`) and Phase B (remote images, `video`, `richText`, `mediaGallery`, `card`, `chips`,
  `skeleton`, `tags`, icons, `row.wrap`, `progress.tone`); handler ids and the previous-tree rule; the limits
  table; `data-sha256:` references; links through `link.open`; renderer fallbacks; X/Y actions and host-reserved
  buttons; the icon list; delivered `setting` nodes; `text.wrap` default; `onIndexChange` only for the user's
  selections; logical px by width.
- §7: the plugin-callable allowlist, empty in v1.1, with per-entry permissions and a wider never-list; L3 anchor
  packs (`bathysphere.l3-anchors/1`) with developer packs; secret fields and `when` settings kept off L3.
- §8: TCP auth without cookies (bearer token, `?token=` on `GET /`, the token subprotocol); `hello` first; ops
  `dialog.answer`, `steam.restart`, `safemode.set`, `remote.pair.complete`, `ui.setting`, `link.open`,
  `copy.done`, `doctor.*` and the Phase H hardware ops; `inst` in surface ops; `update.apply` and
  `plugin.rollback` return consent; the access table; every result shape (ConsentRequest with `source`, `sha256`,
  `background`, `replacesSource`, `systemRead` and `hardware`; `plugins.list` `settings`, `icon`,
  `shimCallsSuspended` and its state order; `health.media`, `health.hardware`, `health.focusAppid`); pushes for
  dialogs, modals, doctor and hardware, toast `durationMs` and `consent.resolved`; at most 64 surface instances
  per connection; host dialogs under the reserved id; `plugin.logs` limits; remote access over HTTPS with paired
  devices only.
- §9: `catalog.json` and strict `revocations.json` (Phase H `providers`); the full target-metadata check; no
  build-time secrets; review repeats hostd's instruction checks with bathys-proto built for wasm; the LLM verdict
  blocks unless `allow_findings`; goal-1 distribution (§9.4).
- §11 (Phase H): hardware through steamos-manager, power-profiles-daemon and Hw1 providers
  (`schemas/hw1.xml`), with bound tiers, leases, confirms, `system.profiles` rules (`minPerfPct` only in a
  `power: "ac"` rule, the within-class order), probe findings in `health.hardware.warnings` that leave L0
  alone, and a never-offered list.

## Changes in v1.2 (Phase D)
Host API 1.2.0 (Conventions): the consent catalogue and its FAQ (§4.1); the permissions `steam.storage`,
`steam.movies` and `system.bluetooth` (§3.3, §5.3, §11.2); `steam.apps.library` (§5.3); store-page sections
(`contributes.storePageSections`, §3.2, §7.4); manifest `backend`, `programs`, `actions`, `steamWrites`,
`upstream` and `contributes.routes` (§3.2); Python backends (§5.1 native mode, §5.5) and Decky frontends (§5.6);
reviewed Steam writes and registrations (§7.2, with the first reviewed one), routes and one Bathysphere Quick Access
tab (§7.3); the fork's `backend`, `programs`, `actions`, `steamWrites`, `routes` and `upstream` in the catalog
(§9.1); budgets and the compatibility metric (§10.2); root actions of reviewed types (§12, `bathys-helper`). Written
from phase 3's first
code: the consent prompt's lines, how hostd builds them and how each renderer links them to the FAQ (§4.1, §8.2); the
backend's `init`, lifecycle, part lines and limits, and its responses over the inline rule through `files/` with
`files.plugin` (§5.1, §5.4, §5.5); `ui.navigate`, the `route` surface
and the frontend stand-ins' build, keys, errors, modals and limits (§5.2, §5.6); approvals per user or for everyone
on the device (`approval.everyone`), the helper's requests, approval key, errors and logs, a lockout that ends at
boot, `time.ntp-on` and `time.ntp-off` and no SSH type (§3.2, §4.1, §12); `bathys-helper` linked with glibc (§2);
the native sandbox's launcher, command line, descriptors and scope, and the `BATHYS_PYTHON` override (§2, §5.1).
Served from phase 3's step C1: hostd admits `backend`, `programs` and `upstream` on every path with their §4.1 lines
and runs Python backends beside their runtimes (§5.5: start order, `ready`, the stop and `uninstall`, a crash of
either as one crash, the 10 s quota check and its suspension, stderr at `warn`, part lines sent on at the runtime's
pace, `ENOTSUP` and health's reason where a backend cannot run); `update.check` counts `backend` and `programs`
(§8.2); `bathys-plugin build` copies a backend's files (§5.6). Served from step C2: hostd admits `actions` on every
path with their §4.1 lines and serves `actions.run`, Home's approval prompt and `actions.list`/`actions.forget`
through the helper, forgetting a plugin's approvals on uninstall, a source switch without `keepData` and a
revocation (§12); a backend's `init` carries its actions' command lines (§5.5); tools/review checks each action
against the types; the catalog offers versions with `actions`, and `update.check` counts them (§8.2). Served from
the packaging step: the release ships the pinned CPython 3.14 with the Decky bridge (§2, §5.5, §9.4), and
`bathys-helper` with `install-helper.sh` and `uninstall-helper.sh`, which install, update and remove it as root,
and the helper's hardened units (§2, §9.4, §12). Served from step C3, pages: hostd admits `contributes.routes` on
every path with the `routes` line, the catalog offers versions with them and `update.check` counts them (§8.2,
§9.1); `ui.navigate` opens a declared route (`route.open`, the route ctx's `params`) or a page of the reviewed list
of Steam pages, after a user activation (§5.2, §5.3, §5.6); shim-l3's route point with the `route.switch` lookup in
both anchor packs (§7.3), Home's and the overlay's route pages (§8.3) and the stand-ins' `useParams` and
`window.open` (§5.6). Served from step C3, Steam: the plugin-callable list's `kind`, `plugins` and `args`, checked by
bathys-proto and read by every tool, and its first ten reviewed entries (§7.2); hostd admits `steamWrites` on every
path with each write's reviewed reason, which every consent renderer shows, refuses a write the list does not hold,
counts `steamWrites` in `update.check` (§8.2) and in the catalog (§9.1), records the API of each consent
(`consentedApi`, §2), runs writes after a press or from an open surface (§5.3), and serves registrations,
`steam.callback` and `steam.unregister` through the shim (§7.1, §7.2); `init` gains `utcOffsets`, and the Decky
stand-ins' `SteamClient` registrations and local `Date` follow them (§5.2, §5.6). Then: callbacks over the rate wait in order instead of being dropped, at most 32 per plugin in hostd and per
registration in the shim, and go with their handle or run (§4, §7.2); hostd looks the device's time zone up every
minute and sends a change to running runtimes as the `zone` line, which the stand-ins' `Date` follows (§5.2, §5.6);
the three `User.*` power registrations need `system.info`, whose FAQ text names sleep, wake and shutdown (§4.1,
§7.2); and the stand-ins answer Steam's older `System.RegisterForOnSuspendRequest` and
`System.RegisterForOnResumeFromSuspend` through them (§5.6). Also: `ui.navigate` gains `back`
and `closeSideMenus`, part of host API 1.2.0 (§5.3), for the stand-ins' `Navigation.NavigateBack`, which closes the
plugin's open route page in Steam, Home or the overlay (`route.close`, §7.1, §8.2, §8.3), and
`Navigation.CloseSideMenus` (`sideMenus.close`, §5.6); Steam's side menus close when a route page opens in Steam,
through `SteamUIStore.CloseSideMenus` and the `route.sideMenus` lookup, and shim-l3 adds one Bathysphere Quick
Access tab that lists the plugins' panels in place of a tab per contribution (§7.3); both anchor packs are now
version 4, and the Vite pack is verified on the public beta of 2026-12-03 (CLSTAMP 11299077) as well (SteamTracking
holds no webpack build newer than the webpack pack's verified one).
For the first downloadable version, measured on EnhancedGV's fork under hostd with the real network: a fork's game-page content is a
component of `definePlugin`'s `gamePageSections`, drawn in its section with the section's ctx (§5.6, §7.3); a game
never installed on the device has an app ctx too, with the name Steam gives it (§5.2, §7.1, §8.2); the stand-ins' globals gain `navigator`'s
languages and `requestAnimationFrame`, a ref's element reads as shown, empty and, as a video, playing, HTML set with
`dangerouslySetInnerHTML` is `richText`, and an enabled button around an image is a `card` (§5.6); and `build`
copies a backend's `package.json` (§5.6).
Decky forks look as they do on Decky (identical, with CSS), and new plugins may choose that look too: manifest `look` (§3.2), element trees
and plugin CSS in Steam (§6.8, §6.9), `render`'s `format` and the `layout` invoke (§5.2), `ui.styles` and `ui.ref`
(§5.3), the shim's `ui.layout`, `styles` and `ref` and the `elements` point (§7.1, §7.3), and the stand-ins' class
tokens, `document`, `showContextMenu` and imported CSS, which the SDK will share (§5.6), all part of host API 1.2.0.
Then bathys-proto checks element trees and plugin CSS
(`ui::elements`, `ui::css`) with `element-components.json`, and §6.8 and §6.9 name the readings it took and its
guards (no `marker`, global names dropped, ids without `%`, spaces or controls, every reference counted by the
elements that paint with it, against the largest element with its id and across a plugin's trees, text counted by its
length, references in cycles dropped, nothing that clips or masks in clip, mask and pattern contents, no reference in
stylesheets or custom properties, no function in `cursor`, drop reports escaped, no `pathLength`, a plugin's trees in one
document counted as one, at most 8 of them, against their own counts and 10,000 more, a cycle through them refused, text counted by length
only where it is drawn again, and the written stylesheet read back and refused unless all but its keyframes are in
`@scope`), and rule 15's paint budget, which shim-l3 applies at draw time.
Then hostd serves them: manifest `look`, `format: "elements"` for shim-l3's instances while the
`elements` point is healthy, each tree checked off its async runtime within a per-plugin budget and counted with the
plugin's trees in its document and its CSS, host media and rich text for the checks, videos muted until a press, drops
logged, `ui.styles`, `ui.ref` and `layout`, and the `styles` and `ref` pushes (§5.2, §5.3, §6.8, §6.9, §7.1, §7.3);
the stand-ins and shim-l3 do not use them yet. Also: only trees delivered together are counted together,
and what may move to Steam's main window is counted there too; a press is an activation only when every tree holding
its handler holds a press, with a press's `type`; `surface.open` answers up to 4 MiB, and an instance whose answer
cannot be sent closes; `ui.styles` is for the element look and ends with its run, and its push waits for a healthy
`elements` point, whose loss closes the element-tree instances; a video's sound is decided when its tree comes, by key
and source; a failed check draws the error card; `layout` boxes only of the tree's nodes, keys of at most 64 bytes;
`ui.ref` only on a node with `ref: true`. Then: a press is looked up in the very tree shim-l3 drew it from
(`rev`, §8.2); a plugin's pushes take a bounded share of shim-l3's queue, its trees and stylesheets coalesced, so it
can neither end nor fill the connection; an instance still opening when the `elements` point fails is closed once
open, and the point's recovery pushes every set, empty ones too; `layout` keys checked against each tree's key set.
Then: a handler id is a press only when every prop of the tree that uses it is one; only the pushes a plugin
starts take its share, closes and the host's sheets being hostd's own; what is queued for a closed target is dropped;
a tree that replaced a queued one leaves the tree shim-l3 drew its place. Then: closes are one per target
shim-l3 has (a close whose open is still queued cancels both), take no place in the queue, a refused `ui.modal.open`
opens no modal (`EBUSY`), and a host message about a plugin that would not fit is dropped rather than end the
connection. Then: a refused `ui.confirm`, `ui.details` or page `ui.navigate` also fails with `EBUSY` and
leaves nothing behind. Then: shim-l3 answers a dialog it has nowhere to draw as its Cancel (§7.3).
Then the stand-ins send them (§5.6, §6.8, §6.9): element-tree nodes keyed by host instance ids, attributes as HTML
and SVG name them, inline styles as CSS, Decky's components by name with their React content in slots, a handler id per
function prop, a `Dropdown`'s options by position, refs as records whose host methods go through `ui.ref` once
`layout` reported their box, the renderer's `document`, `window`'s size from `layout`, imported CSS files and
`document` stylesheets through `ui.styles`, the class maps' tokens and `GamepadButton`; a component handler's `value`
is its first argument; a `Focusable`'s `onFocus` and `onBlur` join `element-components.json` (EnhancedGV's focus
highlights). Also: an element-tree modal always closes on B or a tap outside, through hostd, and every
button a `ConfirmModal` shows closes it; React's commit of a prop wins only over what a record set of it; offsets count
from the parent's content; `scrollLeft` and `scrollTop` can be set; a `ui.ref` call fails when its node leaves or after
5 s without a box, a search's mark goes once answered, and boxes are the tree's; a handler's `value` is nothing else
than rule 6 lists; slots come after a component's children; a long string prop goes in a slot and a long attribute is
cut; attribute values as React DOM writes them; `:not()`; `document.fullscreenElement`; a default CSS import gets its
text only. Then: a long string in a component prop of another kind than `node` is cut, each cut logged once;
the importer's parse tells a CSS import's use, a re-export being one for its text; a search's marks keep a tree within
100 nodes with `ref`; a focus move the user made is a gamepad or keyboard one; and in hostd (§5.3) a plugin's modal the
user closed opens again only after a user activation, and `ui.modal.open` takes 2 calls a second. Then: the
dismissal covers host dialogs (a confirm's Cancel or B, a closed details sheet), the close of a modal's parent and an
already closed modal's id, and `ui.confirm` and `ui.details` take 2 calls a second each; a search's call fails with
`EBUSY` when refs alone hold 100 nodes and with `EINVAL` when its tree unmounts while it waits; a long string in a list
field of another kind than `node` is cut; decorators no longer stop the CSS import's parse. Then: a crash
or stop with a dialog open dismisses nothing, and a press counts from when hostd takes it. Then shim-l3 draws
them (§6.8, §6.9, §7.3): the `elements` point's lookups (`component.<name>`, `classes.<map>` with `key` optional on
class maps), its self-test and health; mounts; elements, attributes and inline styles through React, with no HTML or
script sink; Steam's components and the host-written ones; slots in mounts of their own, a main-window tree's only in
that window; rich text from a `doc`; plugin CSS with class tokens and host media; events with their tree's `rev`, the
innermost element only, moves coalesced; typed text kept while focused; `ui.layout` and the `ref` push; modals through
Steam's modal manager under a host bar, B, a tap outside and Cancel closing them at once; a host dialog over an
element tree. The point is in the test packs only until rule 15's paint budget and frame backstop. Then:
hostd drops a void element's children and a `textarea`'s but its first text, refuses `data-bathysphere-*`,
takes `on…ActionDescription` as strings and keeps the point paused with a developer pack; the stand-ins bubble a
component's DOM event as an element's; shim-l3 sends one `ui.event` per DOM event and stops none, cuts a `value` in
UTF-8, closes a modal on an error in it and gives a slot a boundary, puts the modal bar first, skips mounts in its scans
of Steam's page, reports a component's box (its first host node) and boxes at most 10 times a second, holds focus and
scrolls while a host dialog is open, counts a user move only within a second of a key, and draws a plugin again on
media at most once a frame. Then: hostd refuses `ui.modal.open` while a host dialog of the plugin is open,
keeps `html` to elements that hold flow content and a `textarea`'s texts (shim-l3 joins them), takes a `ConfirmModal`'s
button texts as strings and bounds the slider's and indent numbers; shim-l3 draws a host dialog over an element-tree
modal in it, on top, with the D-pad kept in it and the plugin's events held, caps the modal's parts so its bar stays in
view, keeps a `ModalRoot`'s props but no class names on Steam's containers, keeps a component's node as its `ref` mark
changes, sends every element's enter and leave, makes a disabled `Button` inert, counts no move after a focus it made or
a plugin's commit, writes a plugin's styles at most once every 100 ms, and cuts a `value` as hostd counts escapes.
Then: hostd bounds a slider's range as Steam reads it, its values and notch labels and a marquee's numbers,
and keeps a continuous `step` of 0; shim-l3 reports a component's box again once its `ref` mark comes back, gives a
Quick Access dialog drawn in a main-window modal the renderer's styles there, draws a `doc` only where hostd keeps one,
gives a `ModalRoot`'s content 64% of the window, ends a user move only on its own tree's commit, and forgets a
plugin's last style write with its last element (the user's lone surrogates already went as U+FFFD: the L2 shim's
wire writes every message well-formed).
Then: hostd keeps a slider's range and step as given (Steam walks no steps) and takes only Steam's three
`validValues` words; a commit of any of a plugin's trees in a document ends a user move there for all of them; a
renderer's stylesheet goes into a document once, however it got there.
For fork developers (§5.6): `docs/porting-decky.md` and `bathys-port-check`, the porting report, which runs hostd's
element-tree and CSS checks through plugin-cli's wasm (ops `elements` and `css`) and shim-l3's paint budget in Chromium;
`@bathysphere/fake-host` renders routes and element trees (`render(surface, id, ctx, format)`, the trees kept as the
plugin gives them) and keeps the last `ui.styles`.
Not served yet: §5.5's import offer; the check of `<name>` at
pack and install (until then a backend whose `<name>` is not one path segment does not start, §5.1);
`bathys-plugin build` packing a backend's other files (data and other Python packages, §3.1: it warns of each folder
it leaves out, §5.6), `bin/` programs and C extensions (it and `pack --no-build` still refuse compiled files,
§3.1); each consent line's FAQ text in Home and the overlay (§4.1); and route pages in the web UI (from it a route
opens in Home, §5.6).
