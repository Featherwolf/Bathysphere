# @bathysphere/fake-host

A host emulator for Bathysphere plugins (host API 1.2, [SPEC](../../docs/spec/SPEC.md) §3, §5.2,
§5.3, §6). It runs a plugin bundle the way hostd does, answers every §5.3 broker method with
in-memory fakes under hostd's rules, and drives the plugin like a user and a device would. Use it
for plugin tests (`node:test`, or any runner) and for the dev loop (`bathys-fake-host`, a local
preview page).

```ts
import assert from "node:assert/strict";
import { FakeHost, textContent } from "@bathysphere/fake-host";

const host = await FakeHost.start({
  pluginDir: "dist",                      // manifest.json + main.js
  fixtures: { storage: { notes: ["a"] }, dialogs: { confirm: [true] } },
  clock: "manual",
});
try {
  const panel = await host.render("panel", "main");
  await host.click("Clear");              // a label, a handler id, a query or a predicate
  assert.deepEqual(host.state.storage.get("notes"), []);
  assert.deepEqual(host.callsTo("ui.confirm").map((c) => c.ok), [true]);
  await host.events.emit("battery.changed", { percent: 15, charging: false, ac: false });
  await host.advance(5_000);              // timers run on the host's clock
  assert.match(textContent(panel.tree), /low battery/);
} finally {
  await host.stop();
}
```

## Two modes, one behaviour

| | `native` | `vm` |
|---|---|---|
| Sandbox | the real `bathys-runtime` binary (QuickJS in the WASI sandbox) | a separate Node process: a `node:vm` context with the fake host's own bridge |
| Protocol | §5.2 NDJSON on stdio | the same §5.2 NDJSON on stdio |
| Found by | `runtimeBin`, `BATHYS_RUNTIME_BIN`, or the newest `target/{release,debug}/bathys-runtime` (also under `target/x86_64-unknown-linux-musl/`) in the cwd, the fake-host package or a directory above either | always available |
| Runaway code | the runtime's own limits | a watchdog kills a sandbox busy for `watchdogMs` (default 2000 ms; exit kind `trap`) |
| Memory | `init.memoryLimitMb` | the process heap (`--max-old-space-size`); exceeding it ends only the sandbox (exit kind `oom`) |

`mode: "auto"` (the default) uses the native runtime when it is found, else vm. The host side is
identical in both: the same strict §5.2 decoder (1 MiB lines, exact envelopes, a violation kills
the sandbox and counts as a crash), the same broker, the same tree validation, the same invoke
timeouts (render/activate 5 s, deactivate 2 s, the rest 30 s, paused while a host dialog or a
modal is open), the same counting of late replies.

The vm bridge mirrors the runtime: `globalThis.__bathys` (frozen: `version`, `api`, `manifest`,
`layers`, `locale`, `steamLanguage`, `call`, `onInvoke`, `pushTree` with `inst`, `log`),
`console.*` with the runtime's formatting, timers through the host (`timer.set`/`timer.clear`, at
most 1000 active; the 1001st throws a `RangeError` with `code: "EQUOTA"`), `queueMicrotask`,
`TextEncoder`/`TextDecoder`, `atob`/`btoa`, `structuredClone`, `URL`/`URLSearchParams`; no
`eval`, no `Function` constructor, no WebAssembly, no `Intl`, no imports. The tests in this
package run the same plugins through both modes and assert identical trees, calls and outcomes.

## Options

`FakeHost.start(options)` resolves once the plugin is `ready` and (unless `activate: false`)
activated. It rejects when the sandbox cannot start, load the bundle or answer `activate`; the
sandbox is ended then, so nothing is left running.

| Option | |
|---|---|
| `pluginDir` \| `bundle` \| `entry` | a built plugin directory, a bundled `main.js` source, or a source entry bundled with esbuild (as `bathys-plugin build` does) |
| `manifest` | object or path; default `<pluginDir>/manifest.json` (or the one above `entry`) |
| `mode` | `auto` (default), `native`, `vm` |
| `fixtures` | the fake world (below) |
| `granted` | granted permissions (default: everything the manifest requests) |
| `clock` | `real` (default), `manual` (time moves on `host.advance(ms)`), or a `Clock` |
| `activate` | send `activate` after `ready` (default true) |
| `locale`, `steamLanguage` | `init` values (default `en`, `english`; `null` omits `steamLanguage`) |
| `memoryLimitMb`, `watchdogMs` | sandbox limits (default 64 MiB, 2000 ms) |
| `rateLimits`, `logLimits` | apply the broker's rate/in-flight limits and hostd's log limits (default true) |
| `unscriptedDialogs` | a host dialog nobody scripted is cancelled (`cancel`, default) or waits for `host.dialogs.answer()` (`wait`) |
| `surfacesIn` | `home` (default) or `steam` (L3 surfaces: hardware confirms are refused) |
| `echoLogs` | copy plugin logs to stderr (or `FAKE_HOST_LOGS=1`) |
| `strict` | fail the next `render`, `click`, `change`, `event` or `settle` with a `FakeHostError` when the SDK left an event listener out of `events.subscribe` (its permission or layer is not in the manifest, so the listener would never run); default `BATHYS_FAKE_HOST_STRICT=1`, which `bathys-plugin test` sets. Off, it is an `event-dropped` entry in `host.problems` |

## Driving the plugin

- `render(surface, id, ctx?, format?)` opens a contribution and returns a `SurfaceHandle` (`tree`,
  `previousTree`, `inst`, `ctx`, `errorCard`, `find`, `findAll`, `click`, `change`, `submit`,
  `close`, `rerender`). Panels get the host's focus ctx (the game page or running game);
  game-page sections take `{ appid }`, routes `{ params }`. `format: "elements"` asks for element
  trees (§6.8), kept as the plugin gives them, and `state.styles` holds its last `ui.styles`.
- `click(q)`, `change(q, value)`, `submit(q, text)`, `action(q, "secondary" | "options")`,
  `event(handler, value?, scope?)` send `ui.event` the way a renderer would: the handler must be
  in the newest or previous tree, values are checked against the node (a slider value in range and
  on step, a select option, …), and the right kinds carry user activation (§5.3: not
  `slider`/`textField` `onChange` or `onIndexChange`). Section headers toggle locally. They resolve
  with the handler's reply once the plugin is idle again (they `settle()`), so the tree the SDK
  pushes after the handler (`autoRefresh`) is already in `tree`.
- `close(surface, id)`, `closeModal()` (B on a modal), `command(id)`, `menu(id, appid)`,
  `setSetting(key, value)`, `pressHostCopy()`.
- Device and Steam: `launchGame(appid)`, `stopGame(appid)`, `openGamePage(appid | null)`,
  `setBattery(...)`, `events.emit(name, payload)` (delivered only when the plugin subscribed and
  holds the event's permission; returns whether it was delivered).
- Time: `settle()` waits until the sandbox and the host are idle (vm: the sandbox reports it;
  native: no output for `quietMs`, 25 ms, and on Linux the runtime asleep reading stdin, so a
  runtime a busy machine has not scheduled yet is not taken for idle), `advance(ms)` moves the
  manual clock (firing due timers in order, settling after each, so timers set from a callback
  fire within the same advance), `waitFor(pred)`.
- `invoke(method, params)` / `invokeOutcome(...)` send any §5.2 invoke directly.
- `stop()`, `restart()` (a new sandbox, `activate`, open surfaces rendered again with new `inst`).

## Observing it

`calls` (every broker call with params, result or error), `callsTo(method)`, `toasts`, `logs`
(`source: plugin | runtime | host`, hostd's 50 lines/s and 4 KiB limits with a "n lines
dropped" line), `pluginLogs(level?)`, `pushes` (every `pushTree`, delivered or dropped),
`problems` (invalid trees, protocol violations, late replies, dropped trees and log lines),
`invokes`, `crashes`, `exit`, `stats`, `stderr`, `dialogs.log`, `events.subscribed`,
`events.effective`, `openSurfaces`, `modal`, `settings`, `pid` (the sandbox process), and `state` (the fake world itself:
`storage`, `secrets`, files, knobs, leases, profiles, `launched`, …, readable and writable).

## Fixtures

Everything is optional; the defaults are a handheld with Steam, two games (570 Dota 2 installed,
440 Team Fortress 2), a logged-in user, a Hw1 provider (so every §11 knob exists) and empty
plugin data.

- `settings`, `storage`, `secrets`, `files` (the plugin's `files/`, in a temp dir with the
  50 MiB quota), `assets`, `home` (`fs.home.*`), `systemFiles` (`fs.system.*`).
- `net`: `routes` (a mock table: exact URL or RegExp, method, response or function, `error`,
  `delayMs`), or `server` (forward allowed requests to a local HTTP server with the original
  `Host`), and `dns` (resolved addresses; a non-public one fails with `ENET`, by hostd's address
  rule, exported as `isPublicIp`). The §5.4 rules run
  first: manifest `network` hosts and their toggles, media hosts, dropped request headers, the
  host's `User-Agent` and `Accept-Encoding`, decoded bodies, lowercase joined response headers
  without `set-cookie`, the 5 MiB limit (50 MiB with `saveTo`), inline vs `saveTo`.
- `steam`: `apps` (library, launch options, game files, file versions), `current`, `gamePage`,
  `running`, `user`, `clientRunning`, `callable` (the §7.2 allowlist), `contract` (L2 arities),
  `calls` (answers for `steam.call`), `stores` (`steam.store.get`).
- `device`: identity, `battery`, `sensors`, `provider`, `knobs` (any knob `null` = absent,
  `ENOTSUP`), `leases` held by other plugins, `readBack` failures, `ppdRunning`, `conflicts`.
- `env`, `units`, `health` (`{ l2, l3 }`: a declared layer that is unhealthy is off).
- `dialogs`: scripted answers for `ui.confirm`, `ui.openUrl` sheets and hardware confirms. At
  run time, `host.dialogs.confirm(true)` queues more, `dialogs.next()` / `dialogs.answer(v)` answer
  one that waits.
- `responders`: per-method overrides (a value, or a function of the params that returns the result
  or throws a `BrokerError`). They replace the in-memory fake's own state checks; the method,
  permission, layer, params and rate checks still run first.

## The rules it applies

Every broker call goes through, in order: the call budget (50/s, burst 200), unknown method
(`EINVAL`), permission and layer (`EPERM`, tables generated from bathys-proto in
`src/tables.ts`, `npm run tables`), strict params (exact keys and types, string rules, `null`
only where allowed, size limits: `EINVAL` / `EQUOTA`), the method's rate window and in-flight
limit, then the fake. The fakes implement the state rules: user activation windows (5 s, 2 s for
`ui.openUrl`, consumed once, dialog time excluded), open surfaces for hardware writes, bounds never
clamped (`EINVAL`), leases and their release, hardware confirms, read-back failures, profiles,
first-time and query-string `ui.openUrl` confirms, the clipboard lockout after a host copy,
launch options with bathys-proto's parser and quoting, gamefiles with prefix denial, artwork magic
bytes, and `steam.call` through the plugin-callable never-list. Trees are checked with the SDK's
`validateWireTree`; an invalid render shows the error card, an invalid push is dropped.

## Dev preview

```sh
bathys-fake-host dist/ --watch          # --mode, --port (5175), --fixtures f.json, --renderer, --locale
```

Or from code: `const pv = await startPreview(host); console.log(pv.url)`. The page lists the
plugin's surfaces and commands, draws open surfaces, the modal and host dialogs, and sends what
you do back to the host (`ui.event`, settings, dialog answers, B on a modal, Copy), with the log
and toasts beside it. Trees are drawn by `@bathysphere/renderer` (focus engine, keyboard input)
when it is installed or built in this repository (`BATHYS_RENDERER_DIST` overrides), else by a
built-in fallback that draws each node as a plain HTML control. Trees are passed through
`deliver()`, an approximation of hostd's delivered trees (`Intl` number and date formatting,
`data-sha256:` image references, `richText` as a plain-text document); the tests check that its
output passes the renderer's delivered-tree gate. Start the host with `unscriptedDialogs: "wait"`
so dialogs wait for the page. The server listens on 127.0.0.1 only.

## Known differences from hostd

- No crash backoff or suspension; `restart()` is manual.
- Every `tree` push reaches the surface (and `pushes`); hostd forwards at most 10 trees per
  second per instance to renderers (4 to shim-l3), the newest replacing one still queued, so a
  burst shows the same final tree there with fewer frames in between.
- Surfaces get the plugin's trees, not delivered trees (the preview's `deliver()` is approximate).
- `link.open`, richText sanitising and remote media are not emulated.
- Forwarding to a local `server` skips the public-address check (only `dns` fixtures apply it).
- Profile rule precedence is simplified; artwork images are checked by magic bytes only; the
  manifest is read, not fully validated (use `bathys-plugin validate`).

## Tests

`npm test -w @bathysphere/fake-host` builds, typechecks and runs the suite: the SDK conformance
plugin and the shared `schemas/fixtures/broker/` fixtures (`results.json`, `sdk-calls.json`,
`ui-trees/sdk-generated`) through both modes with identical results, the
§5.2 host side against a scripted runtime, every broker rule, the sandbox's globals and limits,
the test API on an SDK plugin, and the preview. Native-mode tests are skipped when
`bathys-runtime` is not built (`cargo build -p bathys-runtime`).

## License

MIT
