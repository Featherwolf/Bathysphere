<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# compat-ci: the L2 contract CI and the L3 early warning

`bathys_compat` keeps the in-Steam shim (`packages/shim`, layer L2) on the seams that stay
stable across Steam client updates (SPEC §7). It is the production version of Prototype C.
It also checks the L3 anchor packs (`packages/shim-l3/anchors`) against every new public-beta
build, so a Steam UI change that would pause an L3 point is caught while it is still in beta
(see "L3 anchor packs" below).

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
| `check --old contract.json --new contract.json [--steamtracking CLONE [--rev SHA] \| --steamui DIR]` | the CI gate. Prints a readable report; `--json`, `--markdown`. With a build source it also records evidence for each breaking item (Valve's call sites with argument counts, where a removed name went, similar names) | 0 pass, 1 breaking, 2 cannot run |
| `emit-ts [contract.json] --out FILE [--check]` | writes the TypeScript module the shim imports (`--check`: exit 1 if FILE is stale) | 0, 1, 2 |
| `lint PATH... [--contract contract.json]` | the shim lint; `--format json`, `--json-out FILE`, `--max-layer L2`, `--default-layer L3`, `--include-tests`, `--host-internal FILE --plugin-callable FILE`, `-v` | 0 clean, 1 violations, 2 cannot run |
| `fetch-builds --dest DIR [--days 45] [--prefetch latest\|all\|none] [--dfl-dest DIR]` | clones or updates SteamTracking and decky-frontend-lib for CI (see below) | 0, 2 |
| `l3-set --dfl CLONE --dfl-rev REV` | maintenance: regenerates `bathys_compat/data/l3-comparison.json` | 0, 2 |
| `l3-check --steamtracking CLONE [--rev SHA] --pack FILE [--pack FILE] --json F --markdown F` | resolve L3 anchor packs against one build (`--steamui DIR` for a plain folder); `--baseline REV`/`--baseline-steamui DIR` names the last good build for candidates (default: each pack's newest `verified` build) | 0 every lookup of the applicable pack resolves, 1 broken or no pack applies, 2 cannot run |
| `l3-replay --steamtracking CLONE --pack FILE... [--all\|--builds N\|--samples F]` | the L3 check over past builds: when each lookup broke and whether the candidates found the successor; `--allow-partial` for clones that miss some blobs | 0, 2 |
| `l3-gate --l3 l3-webpack.json --l3 l3-vite.json` | the L3 gate over per-pack `l3-check` reports of one build | 0 the pack for the build's bundler era resolves, 1 it is broken or no pack applies, 2 a report is missing or malformed |
| `notify --check check.json --l3 l3-webpack.json --l3 l3-vite.json [--repo O/R] [--dry-run] [--strict]` | open, update or close the one `steam-compat` issue for a run's reports (token from `GITHUB_TOKEN`; see "The steam-compat issue") | 0; when the issue could not be brought in line (API error, missing report): 0 with a warning, 2 with `--strict` (CI uses `--strict`) |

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
| L2, listed | with `--host-internal packages/shim/src/host-internal.json --plugin-callable crates/bathys-steam/plugin-callable.json` (SPEC §7.2): every contract key and `SteamClient.Ns.Method` name and every core store an L2 file uses must also be on one of the two lists, or it is an error (`unlisted-method`, `unlisted-store`). The generated contract module is exempt when it is byte-equal to `emit-ts` output | `packages/shim` (its `npm run lint` passes both lists) |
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
2. `build-contract --offline` for the newest build, `check` against the committed `contract.json`
   (with `--steamtracking`, so `check.json` carries Valve's call sites for each change),
   `emit-ts --check`, `lint packages/shim --max-layer L2` (must be clean) and
   `lint packages/shim-l3 --default-layer L3` (report only).
3. Reports (`check.json/md`, `lint-*.json/txt`, the new contract) are uploaded as the
   `compat-ci-reports` artifact and summarised on the run page.
4. The `l3` job checks each anchor pack on its own (`l3-webpack.json`, `l3-vite.json`, in the
   `compat-ci-l3-reports` artifact); its gate is `l3-gate`.
5. On scheduled runs and manual runs on the default branch, the `notify` job downloads both
   artifacts and runs `notify --strict` (below). It is the only job with a write permission
   (`issues: write`, plus `contents: read`), and it runs no third-party code besides
   `actions/checkout` and `actions/download-artifact`. No other secrets, no pushes.
6. compat-ci's own tests run in the `selftest` job: they need pytest and jsonschema from PyPI, and
   no package from PyPI runs in the `contract` and `l3` jobs, whose reports `notify` acts on.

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

## L3 anchor packs (`l3-check`, `l3-replay`, `l3-gate`)

L3 lookups are data: `packages/shim-l3/anchors/{webpack,vite}.json` (format, kinds and how each
kind resolves statically here and at runtime in shim-l3: `packages/shim-l3/anchors/README.md`).
`l3-check` resolves a pack over one build's `steamui` JS and CSS with a lexical index
(`jsindex.py`: strings, template text, comments, regex literals, brackets; webpack module
factories, ES chunks, top-level bindings, exports; about 2 s for the 28 MB webpack bundle) and
reports, per lookup:

- `resolved`: exactly one match, with evidence (file, line, column, offset, snippet);
- `ambiguous`: every match, and for each the strings found only in it (markers to add);
- `missing`: ranked candidates with evidence and, where it can, a suggested `find`: partial matches
  (the same markers now elsewhere), bindings that say most of the strings the old match said in the
  last good build, class maps with a renamed key, classes whose CSS rules look like the old class's,
  the same class name hashed from another known style file (SteamTracking's `tools/chunk_names.ts`
  at the build's commit, or `--style-paths`, plus the pack's own; never another pack's, so a pack's
  candidates do not depend on which packs are checked with it), readable classes and routes with
  similar names. A class found by name whose CSS rules are less than 30% like the old class's ranks
  below a class found by its rules alone: generic names such as `Container` hash into many files;
- `blocked`: a lookup it depends on did not resolve.

A point (Quick Access tab, game-page section, library context menu, themes) is ok when all its
lookups resolve. Markers are compared as decoded string values and identifier tokens, so the same
pack resolves on SteamTracking's formatted files and on the minified code a client runs.

The `l3` job of `.github/workflows/compat-ci.yml` runs daily: `fetch-builds`, then `l3-check` once
per pack against the newest beta build (one report each), the markdown reports as the job summary
and an artifact, and `l3-gate`: the job fails when the pack for the build's bundler era is broken
or no pack applies. The pack for the other era is report only: it keeps serving stable clients
until they switch too. The `notify` job turns the reports into the `steam-compat` issue (below).

### The year replay for L3

`replay/l3-all-local-builds.md` / `.json`: both seed packs over all 127 builds in the research clone
(2025-11-26 to 2026-11-25, 125 webpack then 2 Vite builds),
`l3-replay --all --offline --allow-partial --jobs 4` (about 13 minutes on 4 cores; re-runs from `--cache` in 3):

| | `steamui-webpack` | `steamui-vite` |
|---|---|---|
| resolves 24 of 24 lookups, exactly one match each | in all 40 webpack builds whose files are all local (incl. the newest, 7857b7d4, CLSTAMP 11229305) | in both Vite builds (a1743f64, 11255874; eadba96c, 11272995) |
| breaks inside its era | none in a year | n/a (two builds) |
| at the Webpack -> Vite switch (a1743f64) | 3 lookups break: the class-map lookups `gamePage.containerClass`, `theme.appDetailsRoot`, `theme.qamContainer`; for all 3 the Vite pack's class is candidate #1, found by CSS rules alike to the old class's (89%, 75%, 41%). No style file names them on that day: SteamTracking's `chunk_names.ts` then listed 30 style files, none of these (it gained 180 more, `quickaccessmenu.module.scss` among them, hours later) | |
| carries over to Vite unchanged | the other 21 (React, ReactDOM, FocusNavNode, Steam components, Quick Access renderers, game-page overview and anchor, route, context menu, readable theme classes): markers are string values and property names, which survived the bundler switch | |

The replay gives each build's candidates only what a daily run of that build would have known:
SteamTracking's `tools/chunk_names.ts` at that build's commit and the pack's own style files,
never another pack's (the Vite pack names the answer for the webpack pack's breaks) or a later
`chunk_names.ts`. An earlier version of this report used both; its scores were higher (0.94, 0.88,
0.70) and, with honest inputs and the ranking of that time, `theme.qamContainer`'s successor would
have been candidate #2, behind a class found only by hashing `Container` with an unrelated style
file (1% alike). Such name-only hits now rank below rule matches (see "missing" above).

85 of the 125 webpack builds miss one or more files in the research clone (mostly
`css/chunk~2dcc5aaf7.css`; 13 builds in September also miss JS); there, a lookup that does not
resolve is reported as unknown, not as a break. Code lookups "moved" (resolved to another webpack
module id or minified name than in the build before) 2 to 30 times each over the year, which is
the churn the markers are chosen to absorb.

## The steam-compat issue (`notify`)

The point of running against the public beta every day is to fix Bathysphere before stable users
get the build. `notify` tells the maintainers, in one GitHub issue labelled `steam-compat` in this
repository, exactly what to fix:

- **Title**: the build and the problems, e.g. `Steam beta CLSTAMP 11255874 (2026-11-19): 6 L2 methods
  removed, 2 L2 signature changes, 1 game-page lookup missing`.
- **Body**: the build (CLSTAMP, SteamTracking commit, date, bundler) and branch (public beta); a
  summary; **what users would see** (which L3 points would pause, which plugin contributions
  depend on them, what each kind of L2 change does to the shim, and which host features and
  plugins use each L2 item, once `packages/shim/src/host-internal.json` and
  `crates/bathys-steam/plugin-callable.json` exist); the L2 table (method, before -> after,
  Valve's call sites in this build); per pack and point the L3 lookups (status, evidence, top
  candidates; snippets and suggested `find` changes folded under each lookup); the pack for the
  other era, report only (when no pack applies, as at a bundler switch, the closest pack is shown
  in full instead, with the candidates for each lookup that breaks, and "next steps" says which
  file to copy and what to change); **next steps**: the exact commands to regenerate `contract.json` and
  `contract.generated.ts` from this build, which pack entries to edit, the `l3-check` command
  that proves the fix against this build, the `verified` entry to add; and links to the run and
  its artifacts.
- **Lifecycle**: the problem set (removed or changed L2 items, L3 lookups of the applicable pack
  that do not resolve, or "no pack applies") has a fingerprint that leaves out the build, line
  numbers and candidates. Same fingerprint as the open issue: nothing happens, however many beta
  builds carry the same break. Different: one comment lists what is new, what was resolved and
  how many are still open, then the description is replaced. Clean (Valve reverted it, or the
  merged PR's `contract.json` / pack accounts for it): one "resolved" comment, and the issue is
  closed. A later break opens a new issue. There is never more than one open notifier issue; if
  there are (a race, a reopened old issue), the one with the current state is kept and the others
  are closed as duplicates.

How to use it:

1. Read "What users would see" to decide how urgent it is (a paused Quick Access tab is the
   goal-1 in-game surface).
2. Follow "Next steps": adapt the shim or edit the pack, prove it with the given `check` or
   `l3-check` command against the beta build, open a PR. compat-ci runs on the PR.
3. Do nothing to the issue: after the merge, the next daily run (or a manual run on the default
   branch: Actions, compat-ci, "Run workflow") closes it. Write notes as comments, because the
   description is replaced on every change, and keep its hidden first lines (the state). Closing
   it by hand while the problem persists only makes the next run open a new one; fix the cause
   instead. Don't put the `steam-compat` label on other issues: `notify` only treats issues and
   comments by the workflow's bot (`github-actions[bot]`, `--bot-login`) that start with its
   hidden marker as its own, but the label is its.

Safety: the reports are artifacts of the same run and still treated as untrusted data. Every
snippet from Steam's files is in a fenced code block whose fence is longer than any backtick run
in it; identifiers are code spans; all other text is escaped so that it cannot form markdown,
HTML, links, images or emoji, and mentions, `#123`/`GH-123` references, commit hashes, URLs and
e-mail addresses get a word joiner so GitHub does not link them. Control characters, bidi
overrides and other invisible characters are removed and every piece is length-capped first (a
1 MB line costs nothing). The only links are built from validated values (the SteamTracking commit
hash, the run URL). The token is read from `GITHUB_TOKEN` and sent only to the API origin:
redirects and pagination links elsewhere are refused.

Failures: a missing or malformed report means the state is unknown, so nothing is changed. API
errors, rate limits (waits up to `--max-wait` seconds on `retry-after` / `x-ratelimit-reset`,
then gives up) and permission problems are reported on stderr, in the job summary and as a
warning annotation. The workflow runs `notify --strict`, which then exits 2: the notify job
fails, so a run where maintainers were not told shows a red "Steam compat issue" job instead of
a green one next to red gates (without `--strict`, `notify` exits 0). A half-finished run (comment posted, update not) is completed by the
next one without a second comment: every comment carries a hidden marker with the revision it
announces. `--dry-run` changes nothing and prints what it would do (it reads the open issues when
`GITHUB_TOKEN` and `--repo` are set; otherwise it assumes none).

What else decides whether someone is told:

- **Scheduled workflows run only from the default branch** (the workflow file on that branch,
  with that branch's code), and GitHub disables them in a public repository after 60 days without
  activity: re-enable them under Actions if that happens. A manual run notifies only on the
  default branch; pull requests and forks never do (the job is skipped there, and a fork's token
  could not write here anyway).
- **GitHub's own notification settings also apply**: the issue reaches people who watch the
  repository (Watch: All activity, or Custom with Issues), who are subscribed to the issue, or who
  are mentioned; nothing in the issue mentions anyone. Failed scheduled runs are reported by
  GitHub Actions to the person who last edited the schedule in the workflow file, according to
  their Settings, Notifications, Actions preferences. GitHub has no per-label subscription:
  maintainers who must hear about a break should watch the repository with at least Issues.
