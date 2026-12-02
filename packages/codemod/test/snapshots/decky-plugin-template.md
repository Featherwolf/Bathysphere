# Porting report: Example Plugin

Converted from the Decky Loader plugin in `decky-plugin-template` by bathys-codemod 0.1.0, for Bathysphere host API 1.1.0 (SPEC v1.1). The converted project builds; it is a skeleton to port from, not a finished port.

## Summary

| | |
|---|---|
| Decky API | @decky/api + @decky/ui (v4) |
| Frontend files converted | 1 |
| Constructs found | 16: 10 high, 1 medium, 2 low, 3 none |
| Python backend | 3 methods in main.py's class Plugin, 2 called from the frontend; plugin.json flags: `debug`, `_root` |
| Permissions | `notifications` |
| Panels | `main` |
| Robustness label | "Runs outside Steam" (declared layers: l1) |
| TODO items | 9 |

Confidence: **high**: the same behaviour in Bathysphere; **medium**: works, with the differences noted; **low**: an approximation, review it; **none**: no equivalent, port it by hand.

## How the port works

- `src/main.tsx` is the Bathysphere plugin (SPEC §5.2): `activate` runs the Decky `definePlugin()` callback once, the panel `main` draws Decky's Quick Access `content`, each Decky route becomes a panel of its own, `deactivate` calls `onDismount`.
- `src/ported/` is the Decky frontend, converted in place: @decky/ui components that have a Bathysphere node were rewritten to it (`B.Section`, `B.Toggle`, …, with `B` the SDK), `toaster.toast` became `host.toasts.show`, `fetch` and `fetchNoCors` became `host.net.fetch`, `showModal(<ConfirmModal>)` became `host.ui.confirm`, Python calls became stubs. Each file keeps `// @ts-nocheck` until it is ported.
- `src/decky/` is the compatibility runtime that keeps the rest running: a small React-like renderer (elements render top-down on every change; `useState`, `useEffect`, context and class components work per component position, and every state change re-renders the whole surface), stand-ins for the remaining @decky/ui components and @decky/api, and for `SteamClient`, `window`, `document` and `localStorage`. Trees it builds are checked with the host's own rules (the SDK's `validateWireTree`) and repaired where they break them, with a line in the plugin log.
- Plugin code never runs inside Steam in Bathysphere (SPEC §0). What Decky did by patching Steam's pages becomes a contribution the host draws (a game-page section, a Quick Access tab, a library context-menu entry), and the Python backend becomes TypeScript in the sandbox, user-run instructions, or a hardware provider.

## Manifest

| Field | Value | From | Confidence |
|---|---|---|---|
| id | io.github.steamdeckhomebrew.decky-plugin-template | the repository URL (https://github.com/SteamDeckHomebrew/decky-plugin-template) | medium |
| name | Example Plugin | plugin.json name | high |
| version | 0.0.1 | package.json version | high |
| description | Decky example plugin. | plugin.json publish.description | high |
| authors | John Doe | plugin.json author | high |
| license | BSD-3-Clause | package.json license | high |
| source | https://github.com/SteamDeckHomebrew/decky-plugin-template | package.json repository | medium |
| categories | template | plugin.json publish.tags | medium |
| icon | assets/logo.png | an image named icon/logo under assets/ | medium |
| permissions: notifications | notifications | toaster.toast → host.toasts.show | high |

## Python backend

Python backends do not run in Bathysphere. Plugin code runs only in the host's sandbox (QuickJS in WASI, SPEC §5): no Python, no processes, no files outside the plugin's own, no root (SPEC §1). Each method the frontend called is a stub in `src/decky/backend.ts` that rejects with `ENOTSUP`. Port each one to:

- **the plugin**: TypeScript in `src/`, using broker methods (`host.storage`, `host.net.fetch`, `host.steam.*`, `host.fs.*`, `host.system.*`, SPEC §5.3) with the permissions they need;
- **contributes.instructions** (SPEC §3.2): commands the user runs themselves in Desktop Mode, shown as a "Run this yourself" card, with an Administrator banner for `sudo`, `systemctl` and the like; the host never runs them;
- **a Hw1 provider** (SPEC §11): privileged hardware control (power limits, fan, charge behaviour, …) lives in a system package that runs as its own non-root user and that hostd talks to over D-Bus. Use the `system.*` broker methods from the plugin; a provider is never part of a plugin.

The Decky backend ran **as root** (`flags` in plugin.json). Bathysphere never runs plugin code as root, so everything privileged needs one of the last two routes.

| Method | Called from | Does | Port to | How |
|---|---|---|---|---|
| `add(left, right)` main.py:11 | src/index.tsx:25 | computation | plugin | Pure logic: port it to TypeScript in the plugin (no permission needed). |
| `long_running()` main.py:14 | not called | emits events, timers | plugin | Background work and events: setTimeout/setInterval in the plugin and host events (SPEC §5.2); call refresh() to redraw. |
| `start_timer()` main.py:36 | src/index.tsx:29 | emits events, timers | plugin | Background work and events: setTimeout/setInterval in the plugin and host events (SPEC §5.2); call refresh() to redraw. |

Lifecycle:

- `_main` (main.py:20) → the plugin's `activate` (5 s) and timers; `contributes.background: true` keeps it running
- `_unload` (main.py:26) → `deactivate` (2 s)
- `_uninstall` (main.py:32) → nothing: hostd deletes the plugin's data on uninstall
- `_migration` (main.py:40; files, plugin data, user home) → nothing: Decky's settings and logs migration has no equivalent (data starts empty)

Backend events (`decky.emit`): `timer_event`. They never arrive; the plugin must produce what they carried itself.

`py_modules/` (`.keep`) is not used: Python does not run.

`defaults/` (1 file): Decky copies these next to the backend; put data the plugin reads under assets/ (read with host.plugin.asset.read).
`backend/` (4 files): backend sources (not converted).

## Constructs

### Plugin entry (definePlugin)

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `content` | 1 | src/index.tsx:79 | the panel "main" (Bathysphere Home, the overlay and the phone; also a Quick Access tab with --qam) | high |
| `definePlugin` | 1 | src/index.tsx:79 | Bathysphere definePlugin in src/main.tsx: activate runs the Decky callback, panel "main" draws `content`, deactivate calls onDismount | high |
| `icon` | 1 | src/index.tsx:79 | a React icon cannot be a manifest icon: the manifest icon is a PNG/JPEG/WebP under assets/ (see the Manifest section) | low |
| `onDismount` | 1 | src/index.tsx:79 | deactivate (2 s timeout) | high |
| `titleView` | 1 | src/index.tsx:79 | the panel title "Decky Example Plugin" | high |

### @decky/ui components

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `ButtonItem` | 2 | src/index.tsx:42, src/index.tsx:50 | Button: a button labelled with its children; Decky's `label` and `description` become caption texts Props left out: `layout` ×2 (Bathysphere lays controls out itself). | high |
| `PanelSection` | 1 | src/index.tsx:40 | Section: a section; `spinner` becomes a busy progress bar at its top | high |
| `PanelSectionRow` | 2 | src/index.tsx:41, src/index.tsx:49 | its children (rows are implicit: its children go straight into the section) | high |

### React

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `useState` | 1 | src/index.tsx:16 | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |

### Python backend calls

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `addEventListener("timer_event")` | 1 | src/index.tsx:87 | never fires: the Python backend that emitted it does not run (the stand-in keeps the listener) | none |
| `callable("add")` | 1 | src/index.tsx:25 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("start_timer")` | 1 | src/index.tsx:29 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |

### Toasts, modals and dialogs

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `toaster.toast` | 1 | src/index.tsx:93 | host.toasts.show({title, body, durationMs}) (1/s, 10/min; title ≤ 64 and body ≤ 300 chars, icons and click handlers are not shown) | high |

### Dependencies, icons and assets

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `FaShip (react-icons)` | 1 | src/index.tsx:17 | nothing: no matching icon name (SPEC §6.7 has a fixed set) | low |

## TODO

1. [ ] The Decky backend ran as root (plugin.json flags). Nothing in Bathysphere runs as root: move admin work to contributes.instructions and hardware control to the system.* broker methods or a Hw1 provider (SPEC §1, §3.2, §11)
2. [ ] Check the plugin id: it must stay the same for every release (pass --id to choose it)
3. [ ] Port the Python method add() (main.py:11): Pure logic: port it to TypeScript in the plugin (no permission needed). (src/index.tsx:25)
4. [ ] Port the Python method start_timer() (main.py:36): Background work and events: setTimeout/setInterval in the plugin and host events (SPEC §5.2); call refresh() to redraw. (src/index.tsx:29)
5. [ ] Move the work behind the backend event "timer_event" into the plugin (timers, host events) and call the listener from there (src/index.tsx:87)
6. [ ] Check the icon: a square PNG reads best (it is drawn small next to the plugin's name)
7. [ ] Point manifest source at the Bathysphere port's repository once it has one
8. [ ] Port the converted React components (src/ported/) to plain Bathysphere render functions over module state, then delete src/decky/ (see How the port works)
9. [ ] Write tests for what you port (test/main.test.ts only checks that every panel renders)

## Files

Generated: `.gitignore`, `BATHYSPHERE-PORT.md`, `LICENSE`, `bathysphere-port.json`, `manifest.json`, `package.json`, `src/decky/api.ts`, `src/decky/backend.ts`, `src/decky/callable.ts`, `src/decky/compat.ts`, `src/decky/dom.ts`, `src/decky/features/toasts.ts`, `src/decky/icons.ts`, `src/decky/missing.ts`, `src/decky/steam.ts`, `src/decky/ui.ts`, `src/main.tsx`, `test/main.test.ts`, `test/tsconfig.json`, `tsconfig.json`.

Converted:

- `src/index.tsx` → `src/ported/index.tsx`

Assets copied: `assets/logo.png`.
