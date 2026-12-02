<!-- SPDX-License-Identifier: MIT -->
# @bathysphere/codemod

`bathys-codemod`: converts a [Decky Loader](https://github.com/SteamDeckHomebrew/decky-loader)
plugin into a [Bathysphere](../../docs/spec/SPEC.md) plugin project (host API 1.1.0, SPEC v1.1
§3, §5.2, §5.3, §6) and writes a porting report next to it. The Decky plugin is only read.

```sh
npx bathys-codemod ~/src/my-decky-plugin --out my-plugin --check
cd my-plugin && npm install
npx bathys-plugin dev        # preview at 1280x800 with @bathysphere/renderer, reloads on save
npx bathys-plugin test       # the generated smoke test: every panel renders in fake-host
```

From a Bathysphere checkout, `npm ci` at the repository root links `bathys-codemod`; its first run
builds `@bathysphere/sdk` and this package (the bin is the small launcher `bin/bathys-codemod.js`,
because npm links a bin only when its file exists and `dist/` is not committed), and `--check` uses
`bathys-plugin`, whose own launcher builds it on first use. The converted project's `package.json`
then links that checkout's `@bathysphere/sdk`, `fake-host` and `plugin-cli` with `file:` paths, so
`npm install` works without a registry (`--deps`).

The result is a skeleton to port from, not a finished port: it validates, builds and renders,
the parts of the Decky UI that have a Bathysphere equivalent use it, and everything else is
listed in `BATHYSPHERE-PORT.md` with what to do about it.

## Options

```
bathys-codemod <decky-plugin-dir> [options]

  --out <dir>           where to write the project (default: <decky-plugin-dir>-bathysphere)
  --id <reverse-dns>    the manifest id (default: from the repository URL, else plugin.json)
  --name <name>         the manifest name (default: plugin.json name)
  --qam                 also contribute a Quick Access tab (L3) with the panel's content
  --check               validate and build the result with bathys-plugin and render every panel in
                        @bathysphere/fake-host; the results go into the report
  --mode vm|native|auto fake-host mode for --check (default vm)
  --stub-missing-deps   stub npm packages that are not installed (so it builds before npm install)
  --force               replace an earlier bathys-codemod output at --out
  --deps auto|registry|checkout
                        how package.json names @bathysphere/sdk, fake-host and plugin-cli:
                        version ranges (registry), or file: paths to the Bathysphere checkout
                        this tool runs from (checkout); auto, the default, picks checkout when
                        it runs from one. Switch file: paths to version ranges before you
                        submit to a catalog, which installs from the public registry
  --json                print the result as JSON
```

Exit codes: 0 converted (and, with `--check`, it validates, builds and renders), 1 conversion or
check failed, 2 usage. The output must not be inside the input (or contain it); a non-empty
output is replaced only with `--force` and only when it holds an earlier `bathysphere-port.json`.
Files are written to a sibling temporary directory and renamed into place.

## What it reads

`plugin.json` (name, author, flags, publish.tags/description/image), `package.json` (version,
licence, repository, dependencies), the frontend entry (`rollup.config.*` input, else
`src/index.tsx` and friends) and every local module it imports, `main.py` and `py_modules/`
(analysed, never converted), `assets/`, `defaults/`, `bin/`, `backend/`, `LICENSE`, `README.md`,
`CHANGELOG.md`. Both `@decky/api` + `@decky/ui` (v4) and `decky-frontend-lib` (v3,
`serverAPI`) plugins are understood.

## What it writes

```
manifest.json              SPEC §3.2: id, name, version, licence, authors, categories, icon,
                           permissions and network hosts inferred from the code, a panel per
                           Decky route, the robustness label from the declared layers
src/main.tsx               the Bathysphere definePlugin: activate runs Decky's definePlugin()
                           callback, panel "main" draws Decky's Quick Access content, each route
                           is a panel, deactivate calls onDismount
src/ported/                the Decky frontend, converted in place (comments and formatting kept)
src/decky/                 the compatibility runtime (see below), backend stubs, icons, stand-ins
                           for npm packages and Decky exports that do not resolve
test/main.test.ts          a smoke test: every panel renders in fake-host without the error card
BATHYSPHERE-PORT.md        the report: every construct found, what it became, confidence, TODOs
bathysphere-port.json      the same, machine-readable (schema bathysphere.codemod-report/1)
package.json, tsconfig.json, README.md, LICENSE, .gitignore, assets/
```

## How constructs map

The frontend is parsed with the TypeScript compiler API and rewritten with text edits, so what is
not rewritten stays exactly as it was.

| Decky | Bathysphere | Confidence |
|---|---|---|
| `definePlugin(() => ({ name, titleView, content, icon, onDismount }))` | `definePlugin` with panel `main` (title from `titleView`/`name`), `deactivate` | high |
| `PanelSection`, `PanelSectionRow` | `ui.section` (spinner → busy `progress`), row unwrapped | high |
| `ButtonItem`, `DialogButton` | `ui.button`; `label`/`description` → caption texts | high |
| `ToggleField`, `DialogCheckbox` | `ui.toggle` (`checked` → `value`; uncontrolled toggles keep their own state) | high |
| `SliderField` | `ui.slider` (notches → step, `valueLabel`) | medium |
| `DropdownItem`, `Dropdown` | `ui.select` (Decky options ↔ string values) | medium |
| `TextField` | `ui.textField` (`bIsPassword` → `secret`) | medium |
| `Spinner`, `SteamSpinner`, `ProgressBar*` | `ui.progress` | high |
| `Field`, `Focusable`, `Tabs`, `SidebarNavigation` | `ui.row` / `column` / `card` / `tabs` | medium |
| `showModal(<ConfirmModal …/>)` | `host.ui.confirm` → `onOK` / `onCancel` | high |
| other `showModal(…)`, `Navigation.Navigate("/route")` | the content in a modal (`ctx.modal`) | low |
| `Navigation.NavigateToExternalWeb`, `window.open` | `host.ui.openUrl` (`ui.openUrl`) | high |
| `toaster.toast` | `host.toasts.show` (`notifications`) | high |
| `fetch`, `fetchNoCors` | `host.net.fetch` (`network`, hosts from literal, constant and template URLs) | medium |
| `localStorage` | kept in `host.storage` (`storage`) | medium |
| `navigator.clipboard.writeText` | `host.clipboard.write` (`clipboard.write`) | high |
| `SteamClient.*` | the matching broker method (`steam.apps.*`, or the plugin-callable allowlist hostd compiles in, read from bathys-proto's export at build time and written into the plugin as `src/decky/callable.ts`; empty in v1.1, so other reads are a manual port) or a logged stand-in | low |
| `callable()`, `call()`, `serverAPI.callPluginMethod()` | a stub in `src/decky/backend.ts` that rejects with `ENOTSUP`, plus a report entry per Python method | none |
| `routerHook.addRoute` | a panel of its own | medium |
| `routerHook.addPatch`, `afterPatch`/`beforePatch`/`replacePatch`, `findModule*`, `findInReactTree`, webpack lookups, Steam CSS class maps, `addGlobalComponent` | L3-only: not supported in plugins (SPEC §0); the report names the closest contribution (`gamePageSections`, `quickAccessTabs`, `libraryContextMenu`) | none |

Python backends do not run in Bathysphere (no Python, processes or root in the sandbox, SPEC §1,
§5). Every method in `main.py`'s `class Plugin` is analysed (what it touches: commands, sysfs,
network, settings, files, D-Bus, events, timers) and the report says where its work goes: the
plugin (TypeScript with broker methods), `contributes.instructions` (commands the user runs in
Desktop Mode), the `system.*` broker methods / a Hw1 provider (SPEC §11) for hardware control, or
nowhere. Simple `get_setting`/`set_setting` methods become `host.storage` calls.

## The compatibility runtime

Converted components still use React's model, so `src/decky/compat.ts` (copied into every output)
provides a small React-like renderer: JSX elements render top-down into Bathysphere UI nodes on
every refresh, hooks (`useState`, `useReducer`, `useEffect`, `useMemo`, `useRef`, `useContext`,
`useSyncExternalStore`, …) keep state per component position, class components and context work,
a component that throws draws a callout instead of the whole panel failing, and DOM elements
(`div`, `p`, `img`, `ul`, …) become text, rows, images and lists. Every tree is checked with the
SDK's `validateWireTree` and repaired where it breaks the host's rules (keys, enum values, ranges,
required props), with a line in the plugin log. Broker calls that need a permission live in
`src/decky/features/*.ts` and are imported only when the manifest declares that permission.

The runtime is meant to be deleted: port the components to plain Bathysphere render functions over
module state, then remove `src/decky/` and the `// @ts-nocheck` line at the top of each converted
file.

## Preview

The output is an ordinary Bathysphere plugin project, so `bathys-plugin dev` previews it in
`@bathysphere/renderer` (fake-host's own HTML when the renderer is not installed), and
`bathys-codemod --check` renders every panel in fake-host and puts the node counts into the report.

## API

```ts
import { convert, checkOutput } from "@bathysphere/codemod";
const result = await convert({ input: "my-decky-plugin", output: "my-plugin", stubMissingDeps: true });
const { results } = await checkOutput(result.output); // validate, build, render
result.addCheck(results);                              // rewrites the report with the results
```

Also exported: `transformFile`, `analyzePython`, `planManifest`, `readProject`, the mapping
tables (`COMPONENT_RULES`, `UI_EXPORTS`, `API_EXPORTS`, …) and the report renderers.

## Tests

```sh
npm test -w @bathysphere/codemod
```

Unit tests (rewriter, transform, Python analysis, manifest planning validated by
`bathys-plugin`'s manifest validator, the compatibility runtime, export lists), an end-to-end test
on `test/fixtures/mini-decky` (converted, validated, built and driven in fake-host in `vm` and,
when `target/*/bathys-runtime` is built, `native` mode), the CLI, and five real Decky plugins
(the Decky plugin template, SDH-AnimationChanger, decky-storage-cleaner, EnhancedGV, OXP3Deck):
each must convert without failures, leave its input untouched, validate and build with
`bathys-plugin`, render every panel in fake-host, and produce the report in `test/snapshots/`
(`UPDATE_SNAPSHOTS=1` accepts a deliberate change). Their locations come only from the
environment: `BATHYS_CODEMOD_RESEARCH` (a directory with `decky-plugin-template`,
`SDH-AnimationChanger` and `decky-storage-cleaner`), `BATHYS_CODEMOD_ENHANCEDGV` and
`BATHYS_CODEMOD_OXP3DECK`; an unset or missing one skips its tests and names the variable. Each
input is pinned by a content digest in `test/snapshots/inputs.json` of the files a conversion reads
(build outputs such as `dist/` and `.test-out/`, dependencies, tool caches and symlinks are left
out, so building or testing the input checkout keeps its pin): another revision is still
converted, validated, built and rendered, but its report snapshot is skipped until
`UPDATE_SNAPSHOTS=1` re-pins it.
