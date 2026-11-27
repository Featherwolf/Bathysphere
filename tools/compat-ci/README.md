<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# compat-ci: the L2 contract CI

`bathys_compat` keeps the in-Steam shim (`packages/shim`, layer L2) on the seams that stay
stable across Steam client updates (SPEC §7). It is the production version of Prototype C.

It never executes anything from Steam's builds or from `@decky/ui`: it reads git objects
(`ls-tree`, `cat-file --batch`) or plain files and runs regexes plus a small lexical scanner over them.

Requirements: Python 3.11+ (standard library only) and git. Tests need pytest
(`requirements-dev.txt`).

```
cd tools/compat-ci
python3 -m bathys_compat <command> --help
python3 -m pytest . -q            # or, from the repo root: python3 -m pytest tools/compat-ci -q
```

## Commands

| command | what it does | exit codes |
|---|---|---|
| `build-contract --steamtracking CLONE [--rev SHA] --dfl CLONE [--dfl-rev REV] --out contract.json` | the contract for one build (default: the newest build commit). `--steamui DIR` reads a plain `steamui` folder instead, e.g. an installed client's `~/.local/share/Steam/steamui` | 0, 2 |
| `replay --steamtracking CLONE --builds N` | "CI on every new Steam build", replayed over past builds: contract names lost, arity drift, store/vgp/GamepadButton breaks, and an L3 comparison set. `--all`, `--samples FILE`, `--days/--since/--until`; `--json`, `--markdown` | 0, 2 |
| `check --old contract.json --new contract.json` | the CI gate. Prints a readable report; `--json`, `--markdown` | 0 pass, 1 breaking, 2 cannot run |
| `emit-ts [contract.json] --out FILE [--check]` | writes the TypeScript module the shim imports (`--check`: exit 1 if FILE is stale) | 0, 1, 2 |
| `lint PATH... [--contract contract.json]` | the shim lint; `--format json`, `--json-out FILE`, `--max-layer L2`, `--default-layer L3`, `--include-tests`, `-v` | 0 clean, 1 violations, 2 cannot run |
| `fetch-builds --dest DIR [--days 45] [--prefetch latest\|all\|none] [--dfl-dest DIR]` | clones or updates SteamTracking and decky-frontend-lib for CI (see below) | 0, 2 |
| `l3-set --dfl CLONE --dfl-rev REV` | maintenance: regenerates `bathys_compat/data/l3-comparison.json` | 0, 2 |

A check that cannot run (bad JSON, missing clone, missing blobs with `--offline`, no files to
lint) exits 2, which CI treats as a failure. A failure to run is never a pass.

## The contract

`contract.json` (committed here, built for the newest build at the time) holds:

- `methods`: every `SteamClient.<Namespace>.<Method>` that `@decky/ui`'s typings declare (what
  plugin authors call) and that Valve's UI references in that build. Each has `arity`, the
  argument counts seen at Valve's own call sites (`[]`: referenced but never called directly, so
  unknown), and `spread: true` if a call site passes `...args`, which says nothing about arity.
- `stores`: the 13 core window stores of SPEC §7 (`contract.CORE_STORES`) that the build registers
  (`window.X =`, `window["X"] =`, `globalThis.X =`, `Object.defineProperty(window, "X", ...)`).
- `vgp_events`: every `vgp_*` gamepad event name; `gamepad_button`: the `GamepadButton` enum.
- `namespaces`: every SteamClient namespace Valve's UI references (the lint uses it to spot
  capability keys outside the contract), `steam_build`, `typings`: provenance.

How the build is read:

- A build is a commit of [SteamTracking](https://github.com/SteamDatabase/SteamTracking) that
  changed `ClientExtracted/steamui/changelist.txt` (the file holds the CLSTAMP). SteamTracking
  extracts the public-beta Linux client; stable and Deck builds are not covered.
- Valve's UI code is every `*.js`/`*.mjs` under `steamui/` except `localization/` and `licenses.js`.
- Call sites: `SteamClient.Ns.Method(`, `SteamClient?.Ns?.Method?.(`, chains split across lines,
  and calls inside a template literal's `${}` (`` `secret=${await SteamClient.OpenVR.GetWebSecret()}` ``).
  Arguments are counted by a scanner that understands strings, template literals (`${}`),
  comments and regex literals (a `/` after a postfix `i++` divides), and ignores a formatter's
  trailing comma (`f(\n  a,\n)` is one argument: Prototype C's first counter got this wrong).
  On the contract build, the counts agree with the TypeScript compiler's parser for all 610 methods. Matches inside string literals
  (log messages such as `"SteamClient.Apps.ContinueGameAction( " + id`) are references, not calls.
- `GamepadButton`: the compiled TypeScript enum that has `OK`, `CANCEL`, `BUMPER_LEFT` and
  `DIR_UP`. Contradicting definitions fail the build of the contract (fail closed), as do an
  empty method list and a missing enum.

`emit-ts` turns it into `packages/shim/src/contract.generated.ts`:

```ts
export const CONTRACT = {
  schema: "bathysphere.l2-contract/1",
  steamBuild: { clstamp, commit, date, bundler },
  METHODS: { "Apps.RunGame": { min: 4, max: 4 }, "Apps.SomeRegister": null, ... },
  STORES: ["SteamUIStore", ...],
  VGP_EVENTS: ["vgp_onbuttondown", ...],
  GAMEPAD_BUTTON: { INVALID: 0, OK: 1, ... },
} as const;
export type ContractMethod = keyof typeof CONTRACT.METHODS;   // also ContractStore, VgpEvent, GamepadButtonName
```

`{ min, max }` is the range of argument counts at Valve's call sites; the adapter's
`call(key, ...args)` checks `args.length` against it. `null` means the arity is unknown: probe `typeof` only.
A test keeps the committed TS file identical to `emit-ts contract.json`.

## The CI gate (`check`)

Breaking, exit 1: a contract method, core store or vgp event that disappeared; a method whose
set of argument counts at Valve's call sites changed; a `GamepadButton` name that was removed or
renumbered. Additions are fine. Warnings (exit 0): a method Valve's UI no longer calls directly
(its arity can no longer be verified), a new `GamepadButton` name reusing an old value.

When it turns red: look at each item (the call sites in SteamTracking, or a probe on a device),
adapt the shim, then commit the new `contract.json` and regenerate the TS module:

```
python3 -m bathys_compat build-contract --steamtracking ST --dfl DFL --out contract.json
python3 -m bathys_compat emit-ts contract.json --out ../../packages/shim/src/contract.generated.ts
```

## The shim lint (SPEC §7)

Every Steam touchpoint is classified. A file's layer comes from a `// @layer L2`,
`// @layer L2-adapter` or `// @layer L3` marker in its leading comments (default L2,
`--default-layer` changes it; a marker after code, or an unknown layer, is an error).

| class | what | where it is allowed |
|---|---|---|
| L2 | capability keys `"Ns.Method"` in the contract | everywhere |
| L2 | `SteamClient` itself, in any form: `SteamClient.Ns.Method`, `SteamClient.Ns["Method"]`, a namespace object (`const apps = SteamClient.Apps`), `SteamClient[ns]`, `window.SteamClient`, `{ SteamClient } = window`, `Reflect.get(window, "SteamClient")`, the string `"SteamClient"` (also escaped, `"Steam\x43lient"`) | only in `@layer L2-adapter` files; static names must be in the contract, and an adapter that accesses SteamClient dynamically must import `contract.generated` or list its keys |
| L2 | the 13 core stores (incl. `LocalizationManager` for localization keys) | everywhere; members are probed at runtime |
| L2 | `vgp_*` events and `GamepadButton.X` from the contract, listening | everywhere |
| L2-adapter | computed or enumerating access to the global object (`window[k]`, `w[k]` for `const w = window`, `Reflect.get(window, k)`, `Object.keys(window)`, `for (k in window)`): the lint cannot see which global it reaches | in `@layer L2-adapter` files (ties the adapter to the contract like dynamic SteamClient access) and `@layer L3` files |
| L3 only | hashed class names, class maps (`*Classes`, `findClass*`), webpack/Vite module lookup (`webpackChunk*`, `__webpack*`, `__vite*`, `import(`), React internals (`__react*`, `_reactInternals`, fiber fields, `_owner`, `SP_REACT`), props/render patching, Steam's focus-tree internals, `toString()` code matching, DOM queries on Steam's markup (`querySelector*`, `getElement*`, `closest`, `elementFromPoint`, tree walkers, `MutationObserver`, also via `.bind`/`.call` or `document["..."]`), dispatching vgp events, Steam globals outside the 13 stores (`window.X`, `window["X"]`, `w.X`, `{ X } = window`, or bare `XStore`/`XManager`/`XCache`/`XController`/`g_X` names the file neither declares nor imports), SteamClient members outside the contract | only in `@layer L3` files, which belong in `packages/shim-l3` (`--max-layer L2` makes an L3 file in `packages/shim` an error) |
| forbidden | dynamic code: `eval` in any form (`window.eval`, `(0, eval)`, `globalThis["eval"]`), `Function(...)`, `.constructor(...)`, string timers, `createElement("script")`, `setAttribute("on…")`, workers, service-worker registration, `document.write`, `javascript:`/`data:` script URLs and JavaScript MIME types, `import("data:…")`; unicode escapes in identifiers (`Steam\u0043lient`); the hostd token on `window` (`window.x = { token }`, `Object.defineProperty(window, …token…)`), in web storage or cookies, or handed to `postMessage`/`dispatchEvent`/`setAttribute`; a file nested too deeply to read | nowhere |

How it reads code: comments are blanked first. Identifier rules run on a copy whose string,
template-text and regex contents are blanked too, so `"SteamClient missing"` in an error message
is not an access, while key and lookup rules also check the decoded value of every string literal.
Type-only positions are not accesses: `x: SteamClient`, `as SteamClient`, `typeof SteamClient`,
`interface`/`type`/`declare global` bodies, `{ SteamClient?: T }` type members and `.d.ts` files.

It is a lexical lint, not a type checker. It follows simple aliases of the global object
(`const w = window as any`) but not aliases through values (`const x = w`, a function's return
value, an object property); a string built at runtime can only reach Steam through a computed
access, which is flagged. Treat it as a guard against mistakes and shortcuts, with code review behind it.

Test files (`*.test.*`, `*.spec.*`, `test/`, `tests/`, `__tests__/`) are skipped unless `--include-tests`:
they run in node with fakes and are never injected into Steam. `node_modules`, `dist`, `build` are skipped.

## How CI gets the Steam builds (`fetch-builds`)

`.github/workflows/compat-ci.yml` runs daily and on pull requests that touch `packages/shim*`
or this directory:

1. `fetch-builds --dest $RUNNER_TEMP/SteamTracking --days 45 --prefetch latest --dfl-dest $RUNNER_TEMP/decky-frontend-lib`
   - clones `https://github.com/SteamDatabase/SteamTracking.git` with
     `git clone --filter=blob:none --no-checkout --single-branch --no-tags --shallow-since=<45 days ago>`
     (commits and trees only), or updates an existing clone in place;
   - if no build commit falls in that window it deepens the history 100 commits at a time;
     shallow-boundary commits are never taken for builds (their diff is unknown);
   - fetches the blobs the scanner reads for the newest build (`steamui/**/*.js`, `*.css`,
     `changelist.txt`, about 40 MB) in one batch, the way git's own promisor code does
     (`git -c fetch.negotiationAlgorithm=noop fetch origin --no-tags --no-write-fetch-head --filter=blob:none --stdin`);
     `--prefetch all` fetches every build in the window (for `replay`);
   - checks out decky-frontend-lib at the revision pinned in `sources.json` (depth 1), so an
     upstream typings change never turns the daily run red by itself. Bump the pin in a reviewed PR.
2. `build-contract --offline` for the newest build, `check` against the committed `contract.json`,
   `emit-ts --check`, `lint packages/shim --max-layer L2` (must be clean) and
   `lint packages/shim-l3 --default-layer L3` (report only).
3. Reports (`check.json/md`, `lint-*.json/txt`, the new contract) are uploaded as the
   `compat-ci-reports` artifact and summarised on the run page. No secrets, no comments, no pushes.

Locally, any SteamTracking clone works; a partial clone fetches missing blobs on demand
unless `--offline` is given. `--cache DIR` caches per-build facts (keyed by the steamui tree id).

## The year replay

`replay` reproduces Prototype C on the 23 sampled builds (`samples/protoC-2026.txt`,
2025-11-26 to 2026-11-25, 21 webpack builds then 2 Vite builds); the committed report is in
`replay/protoC-samples.md` / `.json`:

| | Prototype C | this tool |
|---|---|---|
| contract size | 607 methods (of 718 typed) | 610 (of 715 typed): see below |
| L2 contract names lost | 0 | 0 |
| store / vgp / GamepadButton breaks | 0 | 0 |
| arity flags | 16 in 7 transitions | 17 in 7 transitions |
| arity flags at the Webpack → Vite switch | 0 | 0 |
| L3 lookups broken at Vite | 24 of 24 | 24 of 24 (0 of 26 resolve afterwards) |
| L3 lookups lost between webpack builds | 1 (OOBEUpdateStatusContainer, 2026-09-27) | 0 |

The differences are fixes:

- typings: Prototype C read methods out of a commented-out block (`CommunityItems.DownloadMovie`),
  merged `System.UI` into the top-level `UI` namespace (5 names), and missed generic methods and
  2-space-indented interfaces (`Messaging.RegisterForMessages`, 2 `GameRecording` methods). None of
  the 6 wrong names is referenced as `SteamClient.UI.*`/`CommunityItems.*` by Valve, so 607 + 3 = 610.
- the extra arity flag is `Apps.ScanForInstalledNonSteamApps` `[0] → [1]` (2025-12-31): Valve's
  call site is `SteamClient.Apps?.ScanForInstalledNonSteamApps(e)`, which Prototype C's call-site
  regex did not match because of the optional chaining.
- the webpack-era L3 loss was an artifact of the seam study's CSS parser, which mishandled
  escaped quotes; with the fixed parser 24 of 26 lookups resolve in every webpack build.

Other selections over the same clone (every one: 0 names lost, 0 store/vgp/GamepadButton breaks):

| run | builds | arity flags | L3 at Vite |
|---|---|---|---|
| `--samples samples/protoC-2026.txt` (committed: `replay/protoC-samples.*`) | 23 | 17 in 7 transitions | 24 of 24 lost |
| `--builds 23 --skip-unavailable --offline` | 23 of the 42 builds with JS and CSS local | 17 in 7 transitions | 24 of 24 lost |
| `--all --no-l3 --skip-unavailable --offline` (committed: `replay/all-local-builds-arity.*`) | all 114 builds with JS local (113 consecutive pairs) | 17 in 7 transitions, each pinned to the build that made it | n/a |

The full-history run finds the same 17 changes and no flip-flops, so the 23-build sample missed
nothing among the builds that could be read (13 builds between 2026-09-01 and 2026-11-07 are not
in the research clone; the 2026-09-27 flags cover that gap). `--builds N` samples N builds evenly
over the window and always keeps the first and last build and both sides of every bundle
restructure (a bundler switch or a chunk reshuffle, detected from file names). `--all` compares
every consecutive pair; the daily job's `check` compares the last accepted contract with the newest build. Reading one build takes about 1.5 s (40 MB of JS); `--cache DIR` makes re-runs instant.
