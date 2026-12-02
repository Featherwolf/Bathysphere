# Porting report: Storage Cleaner

Converted from the Decky Loader plugin in `decky-storage-cleaner` by bathys-codemod 0.1.0, for Bathysphere host API 1.1.0 (SPEC v1.1). The converted project builds; it is a skeleton to port from, not a finished port.

## Summary

| | |
|---|---|
| Decky API | @decky/api + @decky/ui (v4) |
| Frontend files converted | 2 |
| Constructs found | 70: 23 high, 15 medium, 25 low, 7 none |
| Python backend | 3 methods in main.py's class Plugin, 3 called from the frontend |
| Permissions | `steam.apps.read` |
| Panels | `main` |
| Robustness label | "Runs outside Steam" (declared layers: l0, l1) |
| TODO items | 10 |

Confidence: **high**: the same behaviour in Bathysphere; **medium**: works, with the differences noted; **low**: an approximation, review it; **none**: no equivalent, port it by hand.

## How the port works

- `src/main.tsx` is the Bathysphere plugin (SPEC §5.2): `activate` runs the Decky `definePlugin()` callback once, the panel `main` draws Decky's Quick Access `content`, each Decky route becomes a panel of its own, `deactivate` calls `onDismount`.
- `src/ported/` is the Decky frontend, converted in place: @decky/ui components that have a Bathysphere node were rewritten to it (`B.Section`, `B.Toggle`, …, with `B` the SDK), `toaster.toast` became `host.toasts.show`, `fetch` and `fetchNoCors` became `host.net.fetch`, `showModal(<ConfirmModal>)` became `host.ui.confirm`, Python calls became stubs. Each file keeps `// @ts-nocheck` until it is ported.
- `src/decky/` is the compatibility runtime that keeps the rest running: a small React-like renderer (elements render top-down on every change; `useState`, `useEffect`, context and class components work per component position, and every state change re-renders the whole surface), stand-ins for the remaining @decky/ui components and @decky/api, and for `SteamClient`, `window`, `document` and `localStorage`. Trees it builds are checked with the host's own rules (the SDK's `validateWireTree`) and repaired where they break them, with a line in the plugin log.
- Plugin code never runs inside Steam in Bathysphere (SPEC §0). What Decky did by patching Steam's pages becomes a contribution the host draws (a game-page section, a Quick Access tab, a library context-menu entry), and the Python backend becomes TypeScript in the sandbox, user-run instructions, or a hardware provider.

## Manifest

| Field | Value | From | Confidence |
|---|---|---|---|
| id | io.github.mcarlucci.decky-storage-cleaner | the repository URL (https://github.com/mcarlucci/decky-storage-cleaner) | medium |
| name | Storage Cleaner | plugin.json name | high |
| version | 1.4.0 | package.json version | high |
| description | Quickly visualize, select and clear shader cache and compatibility data. | plugin.json publish.description | high |
| authors | Matt Carlucci | plugin.json author | high |
| license | GNU | package.json license | low |
| source | https://github.com/mcarlucci/decky-storage-cleaner | package.json repository | medium |
| categories | storage, cleaner, shader, cache, compatdata, compatibility, data, disk | plugin.json publish.tags | medium |
| icon | (none) | no icon or logo image under assets/ (Decky's icon is a React element) | none |
| permissions: steam.apps.read | steam.apps.read | SteamClient.Apps.RegisterForAppDetails | high |

## Python backend

Python backends do not run in Bathysphere. Plugin code runs only in the host's sandbox (QuickJS in WASI, SPEC §5): no Python, no processes, no files outside the plugin's own, no root (SPEC §1). Each method the frontend called is a stub in `src/decky/backend.ts` that rejects with `ENOTSUP`. Port each one to:

- **the plugin**: TypeScript in `src/`, using broker methods (`host.storage`, `host.net.fetch`, `host.steam.*`, `host.fs.*`, `host.system.*`, SPEC §5.3) with the permissions they need;
- **contributes.instructions** (SPEC §3.2): commands the user runs themselves in Desktop Mode, shown as a "Run this yourself" card, with an Administrator banner for `sudo`, `systemctl` and the like; the host never runs them;
- **a Hw1 provider** (SPEC §11): privileged hardware control (power limits, fan, charge behaviour, …) lives in a system package that runs as its own non-root user and that hostd talks to over D-Bus. Use the `system.*` broker methods from the plugin; a provider is never part of a plugin.

| Method | Called from | Does | Port to | How |
|---|---|---|---|---|
| `get_size(dirName, readable)` main.py:38 | src/index.tsx:45, src/index.tsx:50 | Steam files, files | broker | Steam data: host.steam.apps.list/details, host.steam.gamefiles.* (read-only, the app's install dir and prefix), host.steam.user.current (SPEC §5.3). |
| `list_games_with_temp_data(dirName, sortBy)` main.py:52 | src/index.tsx:35, src/index.tsx:40 | Steam files, files | broker | Steam data: host.steam.apps.list/details, host.steam.gamefiles.* (read-only, the app's install dir and prefix), host.steam.user.current (SPEC §5.3). |
| `delete_cache(dirName)` main.py:70 | src/index.tsx:96, src/index.tsx:98 | Steam files, files | broker | Steam data: host.steam.apps.list/details, host.steam.gamefiles.* (read-only, the app's install dir and prefix), host.steam.user.current (SPEC §5.3). |

## Constructs

### Plugin entry (definePlugin)

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `content` | 1 | src/index.tsx:266 | the panel "main" (Bathysphere Home, the overlay and the phone; also a Quick Access tab with --qam) | high |
| `definePlugin` | 1 | src/index.tsx:266 | Bathysphere definePlugin in src/main.tsx: activate runs the Decky callback, panel "main" draws `content`, deactivate calls onDismount | high |
| `icon` | 1 | src/index.tsx:266 | a React icon cannot be a manifest icon: the manifest icon is a PNG/JPEG/WebP under assets/ (see the Manifest section) | low |
| `titleView` | 1 | src/index.tsx:266 | the panel title "Storage Cleaner" | high |

### @decky/ui components

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `ButtonItem` | 4 | src/index.tsx:152, src/index.tsx:173, src/index.tsx:209 (+1) | Button: a button labelled with its children; Decky's `label` and `description` become caption texts Props left out: `bottomSeparator` ×4 (no separators between rows), `layout` ×4 (Bathysphere lays controls out itself). | high |
| `ConfirmModal` | 4 | src/index.tsx:158, src/index.tsx:179, src/index.tsx:215 (+1) | a section with OK and Cancel buttons (inside a modal) (drawn by the compatibility runtime, src/decky/ui.ts) | medium |
| `DialogCheckbox` | 1 | src/index.tsx:106 | Toggle: a toggle (Bathysphere has no checkbox); without `checked` the codemod keeps the value for it | medium |
| `PanelSection` | 2 | src/index.tsx:138, src/index.tsx:195 | Section: a section; `spinner` becomes a busy progress bar at its top | high |
| `PanelSectionRow` | 10 | src/index.tsx:114, src/index.tsx:123, src/index.tsx:139 (+7) | its children (rows are implicit: its children go straight into the section) | high |

### DOM elements and styling

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `<div>` | 13 | src/index.tsx:107 | its children (a text when it holds only text; a row when display: flex) (the compatibility runtime decides at render time) | low |
| `<strong>` | 6 | src/index.tsx:164 | text (no bold) (the compatibility runtime decides at render time) | medium |
| `className=` | 1 | src/index.tsx:268 | ignored: renderers style nodes themselves | low |
| `style=` | 9 | src/index.tsx:107 | ignored, except `display: none` (hides the element) and `display: flex` (a row) | low |

### React

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `useEffect` | 1 | src/index.tsx:12 | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |
| `useState` | 1 | src/index.tsx:12 | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |

### Python backend calls

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `call("delete_cache")` | 2 | src/index.tsx:96, src/index.tsx:98 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `call("get_size")` | 2 | src/index.tsx:45, src/index.tsx:50 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `call("list_games_with_temp_data")` | 2 | src/index.tsx:35, src/index.tsx:40 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |

### Toasts, modals and dialogs

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `showModal(<ConfirmModal>)` | 4 | src/index.tsx:157, src/index.tsx:178, src/index.tsx:214 (+1) | host.ui.confirm({title, body, ok, cancel, destructive}) → onOK/onCancel (the body is plain text, ≤ 4 KiB) | high |

### Steam client

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `SteamClient` | 1 | src/utils.ts:11 | dkSteamClient: a stand-in SteamClient: the methods listed under Steam client map to broker calls; others reject with ENOTSUP | low |
| `SteamClient.Apps.RegisterForAppDetails` | 1 | src/utils.ts:11 | host.steam.apps.details(appid) once, adapted to Steam's field names (unAppID, strDisplayName, iInstallFolder, …); later changes are not reported | medium |

### Steam internals (L3-only)

Decky plugins reach into Steam's own code (webpack modules, React trees, the router, CSS classes). In Bathysphere that is L3-only: the host's shim-l3 owns the few quarantined points (game-page section, Quick Access tab, library context menu) and draws the plugin's own trees there, health-gated per Steam build (SPEC §7.3). The last column is the closest contribution, or "not supported".

| Construct | Count | Where | In Bathysphere | Closest contribution |
|---|---|---|---|---|
| `staticClasses.*` | 1 | src/index.tsx:268 | empty strings: Steam's CSS class maps are L3-only (renderers style Bathysphere nodes themselves) | not supported |

### Dependencies, icons and assets

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `FaBoxOpen (react-icons)` | 1 | src/index.tsx:13 | as an `icon` prop: "edit" (SPEC §6.7); as an element: nothing | medium |

## TODO

1. [ ] Check the licence "GNU": manifest license is an SPDX expression
2. [ ] Check the plugin id: it must stay the same for every release (pass --id to choose it)
3. [ ] Port the Python method delete_cache() (main.py:70): Steam data: host.steam.apps.list/details, host.steam.gamefiles.* (read-only, the app's install dir and prefix), host.steam.user.current (SPEC §5.3). (src/index.tsx:96)
4. [ ] Port the Python method get_size() (main.py:38): Steam data: host.steam.apps.list/details, host.steam.gamefiles.* (read-only, the app's install dir and prefix), host.steam.user.current (SPEC §5.3). (src/index.tsx:45)
5. [ ] Port the Python method list_games_with_temp_data() (main.py:52): Steam data: host.steam.apps.list/details, host.steam.gamefiles.* (read-only, the app's install dir and prefix), host.steam.user.current (SPEC §5.3). (src/index.tsx:35)
6. [ ] Remove the SteamClient uses (there is no SteamClient in the sandbox) (src/utils.ts:11)
7. [ ] Add a square PNG icon under assets/ and set manifest icon
8. [ ] Point manifest source at the Bathysphere port's repository once it has one
9. [ ] Port the converted React components (src/ported/) to plain Bathysphere render functions over module state, then delete src/decky/ (see How the port works)
10. [ ] Write tests for what you port (test/main.test.ts only checks that every panel renders)

## Files

Generated: `.gitignore`, `BATHYSPHERE-PORT.md`, `LICENSE`, `bathysphere-port.json`, `manifest.json`, `package.json`, `src/decky/api.ts`, `src/decky/backend.ts`, `src/decky/callable.ts`, `src/decky/compat.ts`, `src/decky/dom.ts`, `src/decky/features/steam-apps.ts`, `src/decky/icons.ts`, `src/decky/missing.ts`, `src/decky/steam.ts`, `src/decky/ui.ts`, `src/main.tsx`, `test/main.test.ts`, `test/tsconfig.json`, `tsconfig.json`.

Converted:

- `src/index.tsx` → `src/ported/index.tsx`
- `src/utils.ts` → `src/ported/utils.ts`

Assets copied: `assets/Screenshot-1.png`, `assets/Screenshot-2.png`, `assets/Screenshot-3.png`, `assets/Screenshot-4.png`.
