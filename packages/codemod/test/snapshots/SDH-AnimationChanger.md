# Porting report: Animation Changer

Converted from the Decky Loader plugin in `SDH-AnimationChanger` by bathys-codemod 0.1.0, for Bathysphere host API 1.1.0 (SPEC v1.1). The converted project builds; it is a skeleton to port from, not a finished port.

## Summary

| | |
|---|---|
| Decky API | decky-frontend-lib (v3, `serverAPI`) |
| Frontend files converted | 11 |
| Constructs found | 207: 35 high, 56 medium, 98 low, 18 none |
| Python backend | 14 methods in main.py's class Plugin, 8 called from the frontend |
| Permissions | `ui.openUrl` |
| Panels | `main`, `animation-manager` (route /animation-manager) |
| Robustness label | "Runs outside Steam" (declared layers: l1) |
| TODO items | 18 |

Confidence: **high**: the same behaviour in Bathysphere; **medium**: works, with the differences noted; **low**: an approximation, review it; **none**: no equivalent, port it by hand.

## How the port works

- `src/main.tsx` is the Bathysphere plugin (SPEC §5.2): `activate` runs the Decky `definePlugin()` callback once, the panel `main` draws Decky's Quick Access `content`, each Decky route becomes a panel of its own, `deactivate` calls `onDismount`.
- `src/ported/` is the Decky frontend, converted in place: @decky/ui components that have a Bathysphere node were rewritten to it (`B.Section`, `B.Toggle`, …, with `B` the SDK), `toaster.toast` became `host.toasts.show`, `fetch` and `fetchNoCors` became `host.net.fetch`, `showModal(<ConfirmModal>)` became `host.ui.confirm`, Python calls became stubs. Each file keeps `// @ts-nocheck` until it is ported.
- `src/decky/` is the compatibility runtime that keeps the rest running: a small React-like renderer (elements render top-down on every change; `useState`, `useEffect`, context and class components work per component position, and every state change re-renders the whole surface), stand-ins for the remaining @decky/ui components and @decky/api, and for `SteamClient`, `window`, `document` and `localStorage`. Trees it builds are checked with the host's own rules (the SDK's `validateWireTree`) and repaired where they break them, with a line in the plugin log.
- Plugin code never runs inside Steam in Bathysphere (SPEC §0). What Decky did by patching Steam's pages becomes a contribution the host draws (a game-page section, a Quick Access tab, a library context-menu entry), and the Python backend becomes TypeScript in the sandbox, user-run instructions, or a hardware provider.

## Manifest

| Field | Value | From | Confidence |
|---|---|---|---|
| id | io.github.thelogicmaster.sdh-animationchanger | the repository URL (https://github.com/TheLogicMaster/SDH-AnimationChanger) | medium |
| name | Animation Changer | plugin.json name | high |
| version | 1.3.2 | package.json version | high |
| description | A boot/suspend animation management plugin. | plugin.json publish.description | high |
| authors | Justin Marentette | plugin.json author | high |
| license | BSD-3-Clause | package.json license | high |
| source | https://github.com/TheLogicMaster/SDH-AnimationChanger | package.json repository | medium |
| categories | utility, boot-animation | plugin.json publish.tags | medium |
| icon | (none) | no icon or logo image under assets/ (Decky's icon is a React element) | none |
| permissions: ui.openUrl | ui.openUrl | Navigation.NavigateToExternalWeb → host.ui.openUrl | high |

Other https hosts named in the frontend (not fetched by it, so not in `network`): `github.com`.

## Python backend

Python backends do not run in Bathysphere. Plugin code runs only in the host's sandbox (QuickJS in WASI, SPEC §5): no Python, no processes, no files outside the plugin's own, no root (SPEC §1). Each method the frontend called is a stub in `src/decky/backend.ts` that rejects with `ENOTSUP`. Port each one to:

- **the plugin**: TypeScript in `src/`, using broker methods (`host.storage`, `host.net.fetch`, `host.steam.*`, `host.fs.*`, `host.system.*`, SPEC §5.3) with the permissions they need;
- **contributes.instructions** (SPEC §3.2): commands the user runs themselves in Desktop Mode, shown as a "Run this yourself" card, with an Administrator banner for `sudo`, `systemctl` and the like; the host never runs them;
- **a Hw1 provider** (SPEC §11): privileged hardware control (power limits, fan, charge behaviour, …) lives in a system package that runs as its own non-root user and that hostd talks to over D-Bus. Use the `system.*` broker methods from the plugin; a provider is never part of a plugin.

| Method | Called from | Does | Port to | How |
|---|---|---|---|---|
| `getState()` main.py:279 | src/state/index.tsx:57 | computation | plugin | Pure logic: port it to TypeScript in the plugin (no permission needed). |
| `saveCustomSet(set_entry)` main.py:302 | not called | files | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `removeCustomSet(set_id)` main.py:312 | not called | files | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `enableSet(set_id, enable)` main.py:321 | not called | files | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `saveCustomAnimation(anim_entry)` main.py:339 | not called | files | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `removeCustomAnimation(anim_id)` main.py:349 | not called | files | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `updateAnimationCache()` main.py:358 | src/state/index.tsx:75 | network | plugin | Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). |
| `getCachedAnimations()` main.py:366 | src/state/index.tsx:71, src/state/index.tsx:76 | computation | plugin | Pure logic: port it to TypeScript in the plugin (no permission needed). |
| `getCachedAnimation(anim_id)` main.py:374 | not called | computation | plugin | Pure logic: port it to TypeScript in the plugin (no permission needed). |
| `downloadAnimation(anim_id)` main.py:382 | src/state/index.tsx:85 | files, network | plugin | Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). |
| `deleteAnimation(anim_id)` main.py:403 | src/state/index.tsx:92 | files | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `saveSettings(settings)` main.py:413 | src/state/index.tsx:99 | files | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `reloadConfiguration()` main.py:423 | src/state/index.tsx:104 | files | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `randomize(shuffle)` main.py:433 | src/state/index.tsx:109 | files | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |

Lifecycle:

- `_main` (main.py:446; files, network, timers) → the plugin's `activate` (5 s) and timers; `contributes.background: true` keeps it running
- `_unload` (main.py:491) → `deactivate` (2 s)
- `_migration` (main.py:496; files, plugin data, settings, user home) → nothing: Decky's settings and logs migration has no equivalent (data starts empty)

Hosts the backend contacted (add them to `network` when you port the code that needs them): `steamdeckrepo.com`.

## Constructs

### Plugin entry (definePlugin)

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `content` | 1 | src/index.tsx:219 | the panel "main" (Bathysphere Home, the overlay and the phone; also a Quick Access tab with --qam) | high |
| `definePlugin` | 1 | src/index.tsx:219 | Bathysphere definePlugin in src/main.tsx: activate runs the Decky callback, panel "main" draws `content`, deactivate calls onDismount | high |
| `definePlugin((serverApi) => …)` | 1 | src/index.tsx:219 | decky-frontend-lib v3: the runtime passes a serverAPI stand-in (callPluginMethod → backend stubs, routerHook, toaster, fetchNoCors) | medium |
| `icon` | 1 | src/index.tsx:219 | a React icon cannot be a manifest icon: the manifest icon is a PNG/JPEG/WebP under assets/ (see the Manifest section) | low |
| `titleView` | 1 | src/index.tsx:219 | the panel title "Animation Changer" | high |

### @decky/ui components

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `ButtonItem` | 3 | src/index.tsx:76, src/index.tsx:123, src/index.tsx:151 | Button: a button labelled with its children; Decky's `label` and `description` become caption texts Props left out: `layout` ×3 (Bathysphere lays controls out itself). | high |
| `DialogButton` | 4 | src/animation-manager/AboutPage.tsx:63, src/animation-manager/AnimationBrowserPage.tsx:193, src/components/RepoResultModal.tsx:55 (+1) | Button: a button labelled with its children Props left out: `onButtonUp` (no such handler on the Bathysphere node), `onMouseUp` (no such handler on the Bathysphere node), `style` ×3 (no inline styles). | high |
| `Dropdown` | 4 | src/animation-manager/AnimationBrowserPage.tsx:171, src/animation-manager/AnimationBrowserPage.tsx:182, src/animation-manager/InstalledAnimationsPage.tsx:105 (+1) | Select: a select (Decky's bare Dropdown has no label: the menu label is used) | high |
| `DropdownItem` | 3 | src/index.tsx:90, src/index.tsx:101, src/index.tsx:112 | Select: a select; options keep Decky's `data` (non-string data is matched by position) | high |
| `Focusable` | 4 | src/animation-manager/AboutPage.tsx:6, src/animation-manager/AnimationBrowserPage.tsx:202, src/animation-manager/InstalledAnimationsPage.tsx:128 (+1) | Column: a column (a row with flow-children="horizontal"); focus moves between the controls inside it Props left out: `style` ×2 (no inline styles). | medium |
| `Focusable` | 2 | src/animation-manager/AnimationBrowserPage.tsx:153, src/animation-manager/InstalledAnimationsPage.tsx:87 | Row: a row (flow-children="horizontal") Props left out: `style` ×2 (no inline styles). | medium |
| `Focusable` | 1 | src/components/RepoResultCard.tsx:46 | Card: a card that takes A (a Bathysphere card cannot hold controls: if it does, the card's onClick is dropped) Props left out: `className` (no CSS classes), `focusWithinClassName` (no CSS classes), `style` (no inline styles). | low |
| `ModalRoot` | 1 | src/components/RepoResultModal.tsx:34 | its children (the modal is the Bathysphere modal) (drawn by the compatibility runtime, src/decky/ui.ts) | medium |
| `PanelSection` | 3 | src/index.tsx:74, src/index.tsx:87, src/index.tsx:133 | Section: a section; `spinner` becomes a busy progress bar at its top | high |
| `PanelSectionRow` | 8 | src/index.tsx:75, src/index.tsx:89, src/index.tsx:100 (+5) | its children (rows are implicit: its children go straight into the section) | high |
| `Spinner` | 1 | src/animation-manager/AnimationBrowserPage.tsx:146 | Progress: a busy progress bar Props left out: `height` (no Bathysphere equivalent), `width` (no Bathysphere equivalent). | high |
| `Tabs` | 1 | src/index.tsx:187 | Tabs: tabs: the active tab's `content` becomes the children; `renderTabAddon` is not drawn | medium |
| `TextField` | 2 | src/animation-manager/AnimationBrowserPage.tsx:162, src/animation-manager/InstalledAnimationsPage.tsx:96 | TextField: a text field; Decky's onChange(event) is adapted to onChange(value) Props left out: `bShowClearAction` ×2 (the host draws the field), `ref` ×2 (no Bathysphere equivalent). | high |
| `ToggleField` | 2 | src/index.tsx:135, src/index.tsx:143 | Toggle: a toggle: `checked` → `value` | high |

### DOM elements and styling

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `<br>` | 3 | src/animation-manager/AboutPage.tsx:14 | a line break in text (the compatibility runtime decides at render time) | medium |
| `<div>` | 30 | src/animation-manager/AnimationBrowserPage.tsx:145, src/animation-manager/InstalledAnimationsPage.tsx:76, src/components/RepoResultCard.tsx:42 (+2) | its children (a text when it holds only text; a row when display: flex) (the compatibility runtime decides at render time) | low |
| `<form>` | 2 | src/animation-manager/AnimationBrowserPage.tsx:161, src/animation-manager/InstalledAnimationsPage.tsx:95 | its children (unknown element) (the compatibility runtime decides at render time) | low |
| `<h2>` | 6 | src/animation-manager/AboutPage.tsx:7, src/animation-manager/InstalledAnimationsPage.tsx:77 | heading text (the compatibility runtime decides at render time) | medium |
| `<h3>` | 1 | src/components/RepoResultModal.tsx:46 | heading text (the compatibility runtime decides at render time) | medium |
| `<img>` | 1 | src/components/RepoResultCard.tsx:56 | image (asset:, https: on media hosts, or data: sources only) (the compatibility runtime decides at render time) | medium |
| `<li>` | 4 | src/animation-manager/AboutPage.tsx:25 | list item (the compatibility runtime decides at render time) | medium |
| `<p>` | 2 | src/animation-manager/AboutPage.tsx:60, src/components/RepoResultModal.tsx:50 | wrapping text (the compatibility runtime decides at render time) | medium |
| `<source>` | 2 | src/components/RepoResultModal.tsx:39 | its children (unknown element) (the compatibility runtime decides at render time) | low |
| `<span>` | 8 | src/animation-manager/AboutPage.tsx:12, src/index.tsx:198 | text (the compatibility runtime decides at render time) | medium |
| `<ul>` | 2 | src/animation-manager/AboutPage.tsx:24 | list (the compatibility runtime decides at render time) | medium |
| `<video>` | 1 | src/components/RepoResultModal.tsx:38 | not drawn: use the video node (SPEC §6.1, @steam-media sources) (the compatibility runtime decides at render time) | none |
| `className=` | 20 | src/components/RepoResultCard.tsx:30, src/components/RepoResultModal.tsx:47, src/index.tsx:198 | ignored: renderers style nodes themselves | low |
| `style=` | 39 | src/animation-manager/AboutPage.tsx:8, src/animation-manager/AnimationBrowserPage.tsx:145, src/animation-manager/InstalledAnimationsPage.tsx:76 (+3) | ignored, except `display: none` (hides the element) and `display: flex` (a row) | low |

### React

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `createContext` | 1 | src/state/index.tsx:21 | context through the compatibility runtime (providers work: elements render top-down) | medium |
| `useContext` | 1 | src/state/index.tsx:1 | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |
| `useEffect` | 4 | src/animation-manager/AnimationBrowserPage.tsx:1, src/animation-manager/InstalledAnimationsPage.tsx:1, src/index.tsx:16 (+1) | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |
| `useReducer` | 1 | src/animation-manager/AnimationBrowserPage.tsx:1 | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |
| `useRef` | 2 | src/animation-manager/AnimationBrowserPage.tsx:1, src/animation-manager/InstalledAnimationsPage.tsx:1 | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |
| `useState` | 5 | src/animation-manager/AnimationBrowserPage.tsx:1, src/animation-manager/InstalledAnimationsPage.tsx:1, src/components/RepoResultModal.tsx:1 (+2) | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |

### Python backend calls

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `callPluginMethod("deleteAnimation")` | 1 | src/state/index.tsx:92 | a stub in src/decky/backend.ts that resolves {success: false} until ported | none |
| `callPluginMethod("downloadAnimation")` | 1 | src/state/index.tsx:85 | a stub in src/decky/backend.ts that resolves {success: false} until ported | none |
| `callPluginMethod("getCachedAnimations")` | 2 | src/state/index.tsx:71, src/state/index.tsx:76 | a stub in src/decky/backend.ts that resolves {success: false} until ported | none |
| `callPluginMethod("getState")` | 1 | src/state/index.tsx:57 | a stub in src/decky/backend.ts that resolves {success: false} until ported | none |
| `callPluginMethod("randomize")` | 1 | src/state/index.tsx:109 | a stub in src/decky/backend.ts that resolves {success: false} until ported | none |
| `callPluginMethod("reloadConfiguration")` | 1 | src/state/index.tsx:104 | a stub in src/decky/backend.ts that resolves {success: false} until ported | none |
| `callPluginMethod("saveSettings")` | 1 | src/state/index.tsx:99 | a stub in src/decky/backend.ts that resolves {success: false} until ported | none |
| `callPluginMethod("updateAnimationCache")` | 1 | src/state/index.tsx:75 | a stub in src/decky/backend.ts that resolves {success: false} until ported | none |

### Toasts, modals and dialogs

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `showModal(<custom>)` | 2 | src/animation-manager/AnimationBrowserPage.tsx:208, src/animation-manager/InstalledAnimationsPage.tsx:134 | a Bathysphere modal over the current surface (ui.modal.open) drawing the element; it gets closeModal | medium |

### Navigation and routes

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `Navigation.CloseSideMenus` | 1 | src/index.tsx:79 | nothing: Bathysphere surfaces are not Steam's side menus | high |
| `Navigation.Navigate("/animation-manager")` | 1 | src/index.tsx:80 | a route the plugin registered opens as a modal over the current surface; Steam's own pages cannot be opened | medium |
| `Navigation.NavigateToExternalWeb` | 1 | src/animation-manager/AboutPage.tsx:66 | host.ui.openUrl(url): the host's open-URL sheet (https only, within 2 s of a press) | high |
| `routerHook.addRoute("/animation-manager")` | 1 | src/index.tsx:221 | a page of its own: panel "animation-manager" in Bathysphere Home (L1); Navigate() to it opens it as a modal | medium |

### Steam internals (L3-only)

Decky plugins reach into Steam's own code (webpack modules, React trees, the router, CSS classes). In Bathysphere that is L3-only: the host's shim-l3 owns the few quarantined points (game-page section, Quick Access tab, library context menu) and draws the plugin's own trees there, health-gated per Steam build (SPEC §7.3). The last column is the closest contribution, or "not supported".

| Construct | Count | Where | In Bathysphere | Closest contribution |
|---|---|---|---|---|
| `findModule` | 4 | src/index.tsx:169, src/utils/ExtractedClasses.ts:11, src/utils/ExtractedClasses.ts:21 (+1) | finds nothing (undefined): Steam's webpack modules are L3-only | not supported |
| `findSP` | 2 | src/animation-manager/AnimationBrowserPage.tsx:213, src/animation-manager/InstalledAnimationsPage.tsx:141 | finds nothing (undefined): Steam's webpack modules are L3-only | not supported |
| `staticClasses.*` | 1 | src/index.tsx:228 | empty strings: Steam's CSS class maps are L3-only (renderers style Bathysphere nodes themselves) | not supported |

### Browser APIs

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `IntersectionObserver` | 1 | src/animation-manager/AnimationBrowserPage.tsx:131 | dkIntersectionObserver: observes nothing (there is no DOM) | none |

### Dependencies, icons and assets

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `FaDownload (react-icons)` | 1 | src/components/RepoResultCard.tsx:4 | as an `icon` prop: "download" (SPEC §6.7); as an element: nothing | medium |
| `FaRandom (react-icons)` | 1 | src/index.tsx:17 | nothing: no matching icon name (SPEC §6.7 has a fixed set) | low |
| `FaThumbsUp (react-icons)` | 1 | src/components/RepoResultCard.tsx:4 | as an `icon` prop: "thumbs-up" (SPEC §6.7); as an element: nothing | medium |
| `moment` | 2 | src/models/RepoResult.ts:1, src/types/animation.ts:2 | stubbed (src/decky/missing/moment.ts) because it is not installed; run npm install and point the import back at "moment" | low |

## TODO

1. [ ] Check the plugin id: it must stay the same for every release (pass --id to choose it)
2. [ ] Port the Python method deleteAnimation() (main.py:403): Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. (src/state/index.tsx:92)
3. [ ] Port the Python method downloadAnimation() (main.py:382): Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). (src/state/index.tsx:85)
4. [ ] Port the Python method getCachedAnimations() (main.py:366): Pure logic: port it to TypeScript in the plugin (no permission needed). (src/state/index.tsx:71)
5. [ ] Port the Python method getState() (main.py:279): Pure logic: port it to TypeScript in the plugin (no permission needed). (src/state/index.tsx:57)
6. [ ] Port the Python method randomize() (main.py:433): Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. (src/state/index.tsx:109)
7. [ ] Port the Python method reloadConfiguration() (main.py:423): Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. (src/state/index.tsx:104)
8. [ ] Port the Python method saveSettings() (main.py:413): Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. (src/state/index.tsx:99)
9. [ ] Port the Python method updateAnimationCache() (main.py:358): Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). (src/state/index.tsx:75)
10. [ ] Python _main (main.py:446) did background work (files, network, timers): move it to the plugin's activate and timers (manifest contributes.background keeps a plugin running)
11. [ ] Remove findModule(): Steam's internals are not available to plugins (src/index.tsx:169, src/utils/ExtractedClasses.ts:11 (+2))
12. [ ] Remove findSP(): Steam's internals are not available to plugins (src/animation-manager/AnimationBrowserPage.tsx:213, src/animation-manager/InstalledAnimationsPage.tsx:141)
13. [ ] Remove the IntersectionObserver uses (there is no IntersectionObserver in the sandbox) (src/animation-manager/AnimationBrowserPage.tsx:131)
14. [ ] npm install moment and restore the import "moment" (src/types/animation.ts:2, src/models/RepoResult.ts:1)
15. [ ] Add a square PNG icon under assets/ and set manifest icon
16. [ ] Point manifest source at the Bathysphere port's repository once it has one
17. [ ] Port the converted React components (src/ported/) to plain Bathysphere render functions over module state, then delete src/decky/ (see How the port works)
18. [ ] Write tests for what you port (test/main.test.ts only checks that every panel renders)

## Files

Generated: `.gitignore`, `BATHYSPHERE-PORT.md`, `LICENSE`, `bathysphere-port.json`, `manifest.json`, `package.json`, `src/decky/api.ts`, `src/decky/backend.ts`, `src/decky/callable.ts`, `src/decky/compat.ts`, `src/decky/dom.ts`, `src/decky/features/openurl.ts`, `src/decky/icons.ts`, `src/decky/missing.ts`, `src/decky/missing/moment.ts`, `src/decky/steam.ts`, `src/decky/ui.ts`, `src/main.tsx`, `test/main.test.ts`, `test/tsconfig.json`, `tsconfig.json`.

Converted:

- `src/animation-manager/AboutPage.tsx` → `src/ported/animation-manager/AboutPage.tsx`
- `src/animation-manager/AnimationBrowserPage.tsx` → `src/ported/animation-manager/AnimationBrowserPage.tsx`
- `src/animation-manager/InstalledAnimationsPage.tsx` → `src/ported/animation-manager/InstalledAnimationsPage.tsx`
- `src/animation-manager/index.ts` → `src/ported/animation-manager/index.ts`
- `src/components/RepoResultCard.tsx` → `src/ported/components/RepoResultCard.tsx`
- `src/components/RepoResultModal.tsx` → `src/ported/components/RepoResultModal.tsx`
- `src/index.tsx` → `src/ported/index.tsx`
- `src/models/RepoResult.ts` → `src/ported/models/RepoResult.ts`
- `src/state/index.tsx` → `src/ported/state/index.tsx`
- `src/types/animation.ts` → `src/ported/types/animation.ts`
- `src/utils/ExtractedClasses.ts` → `src/ported/utils/ExtractedClasses.ts`

Assets copied: `assets/screenshot.png`.
