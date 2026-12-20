<!-- SPDX-License-Identifier: MIT -->
# @bathysphere/plugin-cli

`bathys-plugin`: create, validate, build, pack, preview and test [Bathysphere](../../docs/spec/SPEC.md)
plugins (host API 1.1.0, SPEC v1.1 §3, §5.2, §5.3, §6).

```sh
npx bathys-plugin create battery-notes --template panel --author "Alice"
cd battery-notes && npm install
npx bathys-plugin dev          # http://127.0.0.1:5175/: the plugin at 1280x800, reloads on save
npx bathys-plugin test         # builds, then runs test/*.test.ts against @bathysphere/fake-host
npx bathys-plugin validate     # manifest, files, bundle, permissions
npx bathys-plugin pack         # io.github.alice.battery-notes-0.1.0.bpk
```

From a Bathysphere checkout: `npm ci` at the repository root links `bathys-plugin`, and its first
run builds `@bathysphere/sdk`, `renderer`, `fake-host` and this package (this needs cargo with the
`wasm32-wasip1` target, for the manifest validator); after that it starts at once, and it rebuilds
a package (and the ones after it in that order) only when its `src/` or build script changed after
its last build (for this package also `wasm/`, `crates/bathys-proto` and
`crates/bathys-steam/plugin-callable.json`, which make `dist/bathys-proto.wasm`), so a source
change is never run stale. The bin is
`bin/bathys-plugin.js`, a small launcher, because npm links a bin only when its file exists and
`dist/` is not committed. A project created by a CLI that runs from a checkout gets `file:` links to
that checkout's packages (see `create`), so its `npm install` works without a registry.

Exit codes: 0 ok, 1 errors (or failing tests), 2 usage. `validate`, `build` and `pack` take
`--json` (machine-readable result with every diagnostic) and `--verbose` (info diagnostics too).
Diagnostics read `severity file:line:col: message [code]`, or `file#/json/pointer` for manifests.

## A plugin project

```
manifest.json            SPEC §3.2, copied into the package byte for byte
src/main.tsx             the entry (or main.ts, main.jsx, main.js; package.json "bathysphere": {"entry"})
assets/                  png, jpg/jpeg, webp, json, cube, txt (≤ 20 MiB), copied as they are
i18n/<lang>.json         string tables (JSON objects)
README.md LICENSE CHANGELOG.md
test/*.test.ts           the plugin's own tests (`bathys-plugin test`)
dist/                    `build` output: exactly the package's files ("bathysphere": {"outDir"})
.bathys/                 the source map and test bundles, never packed
```

Hidden files under `assets/` are left out (with a note under `--verbose`); symlinks, devices and
names outside `[A-Za-z0-9_-][A-Za-z0-9._-]*` per segment are errors.

## Commands

### create `<dir>` `[--template panel|game-page|hardware]` `[--id] [--name] [--author] [--description]` `[--deps auto|registry|checkout]`

Copies the template with substitutions into a new (or empty) directory, in one rename. The id
defaults to `io.github.<author>.<dir>`, the name to the directory name in title case, the author
to the OS user name. The new manifest is validated with bathys-proto before anything is written.

`--deps` decides how the project's `package.json` names `@bathysphere/sdk`, `@bathysphere/fake-host`
and `@bathysphere/plugin-cli`: `registry` writes version ranges (`^0.1.0`); `checkout` writes
`file:` paths, relative to the project, to the packages of the Bathysphere source checkout this CLI
runs from; `auto` (the default) picks `checkout` when the CLI runs from a checkout (it is not under a
`node_modules` directory and `packages/sdk` and `packages/fake-host` sit next to it), else
`registry`. `create` says when it wrote `file:` links. Switch them to version ranges before you
submit to a catalog: its build runs `npm ci` against the public registry only.

| Variant | What it shows |
|---|---|
| `panel` | a panel with a stored counter, a toast, a host-drawn `setting` and a command (`storage`, `notifications`; "Runs outside Steam") |
| `game-page` | a game-page section with the game's details and a panel listing installed games (`steam.apps.read`; "May pause after Steam updates") |
| `hardware` | a TDP slider with `ENOTSUP` handling and a `hardware.changed` listener (`system.info`, `system.performance`) |

Every variant has a strict `tsconfig.json` for the plugin (ES2023 and
`@bathysphere/sdk/runtime-globals`, no DOM or Node) and one for its tests, tests that pass in both
fake-host modes, an icon, README, a BSD-3-Clause LICENSE (the template's licence, naming the author;
they may relicense their own code) and CHANGELOG.

The template is `dist/template/`, copied at build time from the repository's `template/` (the build
fails without it, unless an earlier `dist/template/` is there to keep). Its layout: `template.json`
(`{"variants": {"<name>": ["<dir>", …]}}`, the directories copied in order), or `common/` plus one
directory per variant, or a single project (default variant only). `{{id}}`, `{{name}}`,
`{{description}}`, `{{author}}`, `{{year}}`, `{{packageName}}`, `{{sdkVersion}}`,
`{{fakeHostVersion}}` and `{{pluginCliVersion}}` are replaced in text files (JSON-escaped in
`.json`, `.ts`, `.tsx`, `.js`), `_gitignore` becomes `.gitignore`, and `manifest.json` and
`package.json` get the requested id, name, description, author and Bathysphere package versions
whatever the template spelled. The manifest's `source` (the repository the store builds from) is
`--source <https url>`, else the `origin` remote of the git repository the project is created in
(as an https URL without credentials), else `https://github.com/your-github-name/<dir>`, which
`validate` reports (`manifest.source-placeholder`) until you replace it. `BATHYS_TEMPLATE_DIR`
points at another template.

### validate `[dir]`

1. **Manifest.** bathys-proto's own validator (`Manifest::parse`), compiled to wasm from
   `crates/bathys-proto` (`wasm/`, `dist/bathys-proto.wasm`), as SPEC §3.2 requires: every rule,
   including the ones JSON Schema cannot express (Rust `regex` syntax and size limit for
   launch-option `values`, NFKC folding of reserved names, the Unicode control-character tables,
   uniqueness, `when` toggles, event permissions, scoped-read denylists, instruction admin words,
   `api` against host API 1.1.0). Then `schemas/manifest.schema.json` through Ajv; the schema is
   never stricter than bathys-proto, and if it ever is, that is reported as an error too. Duplicate
   JSON keys are errors. Each issue carries its JSON Pointer and line/column. A missing validator
   fails closed.
2. **Package files.** Asset types and magic bytes (a `.png` that is not a PNG, a `.json` that is
   not JSON, text assets that are not UTF-8), compiled binaries, the 20 MiB asset limit, i18n tables,
   names, symlinks, ASCII case clashes, README and LICENSE (warnings: the catalog requires them),
   and every package path the manifest names (`main`, icons, look LUTs) against the files the
   package will hold (`Manifest::check_package_paths`).
3. **Bundle**, in memory, exactly as `build` makes it (below).
4. **Permissions vs calls** (warnings both ways): a `host.*` call whose permission the manifest
   does not request fails with `EPERM`; a requested permission nothing uses still shows in the
   consent prompt. The CLI scans the plugin's own sources (esbuild transform + acorn, with source
   maps for the original lines): `host.<path>` chains (also via `import * as sdk`,
   `const s = host.storage`, `const { toasts } = host`), raw `call("<method>")`,
   `host.call(…)`, `__bathys.call(…)`, and event listeners (`host.events.on("battery.changed")`
   needs `system.info`; a listener whose permission is missing is `events.permission-missing`,
   because the SDK leaves it out of `events.subscribe` and it never runs). A permission that only
   widens another method's result (`steam.shortcuts.read` on `steam.apps.list` and `steam.apps.details`,
   `system.power.advanced` on `system.sensors.read`) counts as used by that
   method (bathys-proto's `widens` table). The `network` permission with no `network` entry and no
   `media` hostname to reach is `permission.network-unused` (the manifest is still valid). The wrapper → method table is checked in the tests against every leaf of
   the real SDK's `host` object; method → permission comes from bathys-proto (wasm).
   When tools/review is available (`BATHYS_REVIEW_CLI`, the installed `@bathysphere/review`, or
   `tools/review` in the checkout), `validate` and `pack` also run its deterministic stage as a
   separate process (it is GPL-2.0-or-later; nothing of it is linked into this MIT package) and
   use its permission table (live code only, through the SDK's bundle) and its findings: `package.*`
   rules at high or critical are errors, other medium-and-above findings are warnings. A review
   that predates this host API (it calls a v1.1 broker method unknown, or refuses an `api` range
   bathys-proto accepts) is detected: its manifest, broker and permission results are dropped (one
   `review.stale` warning) and the CLI's own scan decides. `--no-review` (or
   `BATHYS_REVIEW_CLI=off`) skips it. When the checkout has `tools/review` but it is not built,
   `validate` says so (`review.unbuilt`) instead of falling back silently, and when its `dist/`
   is older than its `src/` it warns that the review ran older rules (`review.build-stale`). The
   review gets this
   CLI's `bathys-proto.wasm` (`BATHYS_PROTO_WASM`), which it uses as its oracle.
   An event listener whose permission is missing is `events.permission-missing`: the SDK leaves
   the event out of `events.subscribe` (with only a log line), so the listener never runs. The
   permissions that widen other methods' results (bathys-proto's `caps::WIDENS`:
   `steam.shortcuts.read`, `system.power.advanced`) count as used when one of those methods is
   called, but never make themselves look needed.

### build `[dir]`

Validates, then writes the package directory in one rename (a running dev host never sees a half
package): `manifest.json`, the bundled main module at the manifest's `main`, `assets/`, `i18n/`
and the docs. The bundle (esbuild):

- one ES2023 module, `format: esm`, `platform: neutral`, JSX `automatic` with `jsxImportSource:
  "@bathysphere/sdk"`, tree-shaken, **not minified** (tools/review treats minified code as
  obfuscation), deterministic (the same sources and dependencies give the same bytes, which the
  catalog's rebuild-and-compare step needs, SPEC §9.3);
- no `import()` (the runtime has no module loader), no Node built-ins (`node:*`, or a bare
  `fs`/`path`/… that is not an installed npm package), no URL imports;
- checked after bundling with acorn: parses as ES2023, no `import`/`export … from`/`import()`, no
  CommonJS `require` leftovers; references to globals the runtime does not have (`process`,
  `Buffer`, `window`, `document`, `fetch`, `Intl`, `WebAssembly`, …; `typeof` guards and local
  bindings do not count) and calls of `eval`/`Function` are warnings;
- the source map goes to `.bathys/<main>.map` (with sources), never into the package, and the
  module carries no `sourceMappingURL`;
- `@bathysphere/sdk` comes from the project; if the project does not install it, from this CLI's
  own dependency, with a warning (the build is then not reproducible elsewhere).

The size report lists the main module (raw and gzipped), your code vs dependencies, the ten
largest inputs, the assets against their 20 MiB and the package total.

`--decky` builds a Decky fork's unchanged frontend instead (SPEC §5.6): the entry is
`src/index.tsx` (or `.ts`, `.jsx`, `.js`), whose `definePlugin` callback `@bathysphere/decky`'s loader
starts; `@decky/ui`, `@decky/api`, `decky-frontend-lib` and `react-dom` resolve to `@bathysphere/decky`
(their deep `dist/logger` to its `Logger`), `react` and `react/jsx-runtime` to its React 18.3.1 and
`scheduler` to its microtask scheduler; JSX follows the fork's own tsconfig; `__PLUGIN_NAME__` and
`__PLUGIN_VERSION__` come from `plugin.json` and `package.json`; dynamic `import()` is bundled in;
imported images become `asset:<path>` references (an image from outside `assets/` is copied to
`assets/<its path>`, since the package holds only `assets/`), imported CSS and Sass files (Sass compiled, their `@import`s bundled in)
stylesheets added to the stand-ins' `document.head` when their module runs (SPEC §6.9), or their text for a default
import (`import css from "./x.css"`) or a re-export, and other imported files empty strings. `window`, `document`, `localStorage`, `fetch`,
`navigator`'s `language` and `languages` and `Intl`'s `DateTimeFormat` and `NumberFormat` are the stand-in's globals
there, so neither `build` nor `pack` reports them (they report `XMLHttpRequest`, which throws `ENOTSUP`, and any other
member of `navigator` and `Intl`). With a manifest `backend` (a fork's
Python backend, SPEC §5.5), every build also copies `plugin.json`, `package.json`, the `.py` files beside the
manifest and `py_modules/` into the package as they are. Nothing else of the backend's is packed
yet: each other folder gets a warning (`package.backend-folder-left-out`), since a backend that
reads it fails when it runs.

### pack `[dir]` `[--decky]` `[--out file.bpk]` `[--no-build]`

Builds (`--decky` as for `build`; or, with `--no-build`, takes `dist/` as it is after the same
checks, refusing compiled files as `build` does (`package.executable`) and files outside the §3.1
layout, which with a manifest `backend` takes any other file the backend uses), then writes
`<id>-<version>.bpk`: a gzip-compressed POSIX ustar archive in the layout bathys-store's own writer
uses:

- entries sorted by path bytes, every directory listed explicitly as `name/` before its children;
- ustar headers (`ustar\0`, `00`), mode 0644 for files and 0755 for directories, uid/gid 0, empty
  owner names, mtime 0, zero-padded octal fields; a path over 100 bytes uses the ustar prefix when
  it splits at a `/`, else a pax `path` record; two zero blocks end the archive;
- regular files and directories only, `[A-Za-z0-9._/-]` names, at most 2,000 entries and 50 MiB;
- one gzip member with a fixed header (no name, mtime 0, XFL 2, OS 255), compressed by this
  package's own DEFLATE encoder (`src/deflate.ts`), so the bytes do not depend on the zlib inside
  Node: the same files give the same `.bpk` on every machine and Node version.

For the same files the tar inside is byte for byte what bathys-store's writer
(`package::write::pack_tar`) makes, and the gzip header matches its `pack`; only the DEFLATE stream
comes from a different encoder, so a `.bpk` from bathys-store's `pack` has other bytes but the same
content digest.

The archive is read back with a strict reader (one member, CRC-32 and size, no trailing bytes,
checksums, no links, duplicates or traversal) and compared file by file, bathys-proto checks the
manifest's package paths against its entries, and tools/review checks the `.bpk` itself when
available. The file appears (by rename) only when everything passed; its SHA-256 is printed.

### dev `[dir]` `[--port 5175] [--mode auto|native|vm] [--fixtures f.json] [--locale tag] [--renderer auto|builtin]`

Watches the project, rebuilds on every change and runs the package in `@bathysphere/fake-host`
(native `bathys-runtime` when built, else the vm sandbox). The preview page draws the plugin with
`@bathysphere/renderer` in a 1280x800 frame (the Steam Deck's screen; scaled down to fit a smaller
window, never re-laid out), with the renderer's focus engine on the keyboard (arrows, Enter = A,
Escape = B, X, Y, Q/E = LB/RB; click the frame to give it the keys) and any standard-mapping
gamepad. Around the frame: the plugin's surfaces (game-page sections with an appid), commands,
settings, an event emitter, open instances, toasts and the log. Dialogs and modals appear in the
frame, answered there.

When a host starts, the first panel (else the first Quick Access tab) is opened, so the page does
not start on an empty frame. Hot reload: a rebuild with the same manifest restarts the plugin in the same fake host, so the
fake world (storage, files, knobs) survives, open surfaces are rendered again and focus is
restored by key; a changed manifest (or fixtures file) starts a new host. A failed build leaves
the last good plugin running and shows the errors over the frame. The server proxies fake-host's
preview API (`/state`, `/events`, `/api/*`, `/media`, `/renderer/*`) and adds `/dev/status`,
`/dev/events` (build and reload events) and `POST /dev/rebuild`; it listens on 127.0.0.1 only.
Without the renderer (`--renderer builtin`, or not installed), the frame shows fake-host's own
fallback page.

### test `[dir]` `[--mode auto|native|vm]` `[-- <node --test options>]`

Builds, then bundles `test/**` and `src/**` files named `*.test.{ts,tsx,mts,js,jsx,mjs}` into
`.bathys/test/` (TypeScript and JSX, packages left external) and runs them with
`node --test --enable-source-maps` (spec reporter unless you pass one) in the project directory.
`@bathysphere/fake-host` and `@bathysphere/sdk` resolve to the project's own copies, else to this
CLI's. The tests see `BATHYS_PLUGIN_DIR` (the fresh package directory), `BATHYS_PLUGIN_ROOT` and,
with `--mode`, `BATHYS_FAKE_HOST_MODE`:

```ts
const host = await FakeHost.start({ pluginDir: process.env.BATHYS_PLUGIN_DIR!, mode: (process.env.BATHYS_FAKE_HOST_MODE ?? "auto") as "auto" });
await host.click("Add"); // resolves once the plugin is idle again, the re-rendered tree included
```

The tests also see `BATHYS_FAKE_HOST_STRICT=1`, which makes fake-host strict: an event listener the
SDK left out of `events.subscribe` (its permission is missing) fails the test instead of only
logging.

## Programmatic API

```ts
import { loadProject, analyze, buildProject, packProject, createProject, startDev, runTests } from "@bathysphere/plugin-cli";
```

Also exported: `checkoutPackages` (the source checkout `create` links, if any),
`protoValidateManifest`, `protoCheckPackage`, `protoTables` (the wasm validator),
`checkManifest`, `bundle`, `checkBundle`, `packBpk`, `packTar`, `readBpk`, `readTar`, `gzip`,
`gunzipStrict`, `deflateRaw`, `inflateRaw`, `scanUses`, `permissionTable`, `runReview`.

## Building this package

`npm run build -w @bathysphere/plugin-cli`: esbuild and tsc for `src/`, `cargo build --release
--target wasm32-wasip1` for `wasm/` (a crate outside the repository's Cargo workspace that wraps
`crates/bathys-proto`; needs the `wasm32-wasip1` target), the manifest schema and the template.
Without cargo an existing `dist/bathys-proto.wasm` is kept; with none the build fails, because
validation must not run without bathys-proto. The wasm module gets five WASI functions with
nothing behind them (randomness for hash maps, an empty environment, `fd_write` for a panic
message, `proc_exit`); a fresh instance answers each request.

## Tests

`npm test -w @bathysphere/plugin-cli` builds, type-checks and runs the `node:test` suite: the wasm
validator against every `schemas/fixtures/manifests` fixture (and the SDK's layer and robustness
computation), the DEFLATE encoder and decoder against zlib in both directions, the tar layout and
the strict reader, a byte snapshot of a fixed archive and of a packed project
(`test/snapshots/`, `UPDATE_SNAPSHOTS=1` to accept a deliberate change), determinism across
directories, mtimes, modes and runs, GNU tar, Python's `tarfile`, tools/review's archive checker
and bathys-store (`bathys-catalog init`, `add-package`, `verify`) on packed `.bpk` files, every
bundle rule, the permission scan and the wrapper table against the real SDK, every template
variant end to end (create, validate, build, its own tests in vm and native mode, pack, `tsc`),
`build --decky` end to end (two synthetic Decky plugins driven in `@bathysphere/fake-host`),
`file:` links from a checkout and `--deps registry`, the bin launcher (same output and exit codes
as `dist/cli.js`, and its first-run build of the missing packages in order),
the dev server (hot reload, build errors, manifest changes, 127.0.0.1 only) and the dev page in
Chromium (1280x800, keyboard, a fake gamepad, focus kept across a hot reload), and the binary's
exit codes and output. Tests that need tar, Python, Playwright, tools/review, `bathys-catalog` or
`bathys-runtime` skip with a note when those are absent.

## License

MIT. The template a new project starts from is the repository's `template/` (BSD-3-Clause, see its
README), copied into `dist/template/` at build time; the project's own LICENSE names its author.
