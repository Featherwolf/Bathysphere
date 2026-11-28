# Porting report: EnhancedGV

Converted from the Decky Loader plugin in `EnhancedGV` by bathys-codemod 0.1.0, for Bathysphere host API 1.1.0 (SPEC v1.1). The converted project builds; it is a skeleton to port from, not a finished port.

## Summary

| | |
|---|---|
| Decky API | @decky/api + @decky/ui (v4) |
| Frontend files converted | 38 |
| Constructs found | 514: 84 high, 134 medium, 261 low, 35 none |
| Python backend | 24 methods in main.py's class Plugin, 20 called from the frontend |
| Permissions | `network`, `notifications`, `steam.apps.read`, `ui.openUrl` |
| Panels | `main` |
| Robustness label | "Runs outside Steam" (declared layers: l0, l1) |
| TODO items | 34 |

Confidence: **high**: the same behaviour in Bathysphere; **medium**: works, with the differences noted; **low**: an approximation, review it; **none**: no equivalent, port it by hand.

## How the port works

- `src/main.tsx` is the Bathysphere plugin (SPEC §5.2): `activate` runs the Decky `definePlugin()` callback once, the panel `main` draws Decky's Quick Access `content`, each Decky route becomes a panel of its own, `deactivate` calls `onDismount`.
- `src/ported/` is the Decky frontend, converted in place: @decky/ui components that have a Bathysphere node were rewritten to it (`B.Section`, `B.Toggle`, …, with `B` the SDK), `toaster.toast` became `host.toasts.show`, `fetch` and `fetchNoCors` became `host.net.fetch`, `showModal(<ConfirmModal>)` became `host.ui.confirm`, Python calls became stubs. Each file keeps `// @ts-nocheck` until it is ported.
- `src/decky/` is the compatibility runtime that keeps the rest running: a small React-like renderer (elements render top-down on every change; `useState`, `useEffect`, context and class components work per component position, and every state change re-renders the whole surface), stand-ins for the remaining @decky/ui components and @decky/api, and for `SteamClient`, `window`, `document` and `localStorage`. Trees it builds are checked with the host's own rules (the SDK's `validateWireTree`) and repaired where they break them, with a line in the plugin log.
- Plugin code never runs inside Steam in Bathysphere (SPEC §0). What Decky did by patching Steam's pages becomes a contribution the host draws (a game-page section, a Quick Access tab, a library context-menu entry), and the Python backend becomes TypeScript in the sandbox, user-run instructions, or a hardware provider.

## Manifest

| Field | Value | From | Confidence |
|---|---|---|---|
| id | io.github.featherwolf.enhancedgv | plugin.json author and name | low |
| name | EnhancedGV | plugin.json name | high |
| version | 0.21.1 | package.json version | high |
| description | Enhanced Game View — brings the Steam store page onto your library game-detail page: trailers, screenshots, description, features, reviews, Steam Deck compatibility and update history, below the Play button. | plugin.json publish.description | high |
| authors | Featherwolf | plugin.json author | high |
| license | BSD-3-Clause | package.json license | high |
| categories | library, store, media, reviews | plugin.json publish.tags | medium |
| icon | (none) | no icon or logo image under assets/ (Decky's icon is a React element) | none |
| permissions: network | network | fetch → host.net.fetch | high |
| permissions: notifications | notifications | toaster.toast → host.toasts.show | high |
| permissions: steam.apps.read | steam.apps.read | SteamClient.Apps.RegisterForAppDetails | high |
| permissions: ui.openUrl | ui.openUrl | Navigation.NavigateToExternalWeb → host.ui.openUrl | high |
| network | 2 fetch call(s) with computed URLs | src/dashPlayer.ts:115, src/dashPlayer.ts:205 | low |
| media.images | @steam-media | Steam media URLs in the source (store images and videos) | medium |

Other https hosts named in the frontend (not fetched by it, so not in `network`): `github.com`.

## Python backend

Python backends do not run in Bathysphere. Plugin code runs only in the host's sandbox (QuickJS in WASI, SPEC §5): no Python, no processes, no files outside the plugin's own, no root (SPEC §1). Each method the frontend called is a stub in `src/decky/backend.ts` that rejects with `ENOTSUP`. Port each one to:

- **the plugin**: TypeScript in `src/`, using broker methods (`host.storage`, `host.net.fetch`, `host.steam.*`, `host.fs.*`, `host.system.*`, SPEC §5.3) with the permissions they need;
- **contributes.instructions** (SPEC §3.2): commands the user runs themselves in Desktop Mode, shown as a "Run this yourself" card, with an Administrator banner for `sudo`, `systemctl` and the like; the host never runs them;
- **a Hw1 provider** (SPEC §11): privileged hardware control (power limits, fan, charge behaviour, …) lives in a system package that runs as its own non-root user and that hostd talks to over D-Bus. Use the `system.*` broker methods from the plugin; a provider is never part of a plugin.

| Method | Called from | Does | Port to | How |
|---|---|---|---|---|
| `get_appdetails(appid, lang, cc)` main.py:2678 | src/api.ts:26 | files, network, timers | plugin | Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). |
| `get_reviews(appid, lang)` main.py:2713 | not called | files, network, timers | plugin | Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). |
| `get_reviews_list(appid, review_type, lang)` main.py:2793 | src/api.ts:47 | files, network, timers | plugin | Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). |
| `get_news(appid, count)` main.py:2836 | not called | files, network, timers | plugin | Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). |
| `get_switch_news(title)` main.py:2900 | not called | files, network | plugin | Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). |
| `get_deck(appid, lang)` main.py:2927 | not called | files, network, timers | plugin | Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). |
| `get_all(appid, lang, cc)` main.py:2942 | src/api.ts:17 | network, timers | plugin | Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). |
| `get_all_provider(provider, id, lang, cc)` main.py:3424 | src/api.ts:32 | files, network, timers | plugin | Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). |
| `test_igdb(game_appid)` main.py:3503 | src/api.ts:167 | files, network, timers | plugin | Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). |
| `resolve_game(game_appid, is_shortcut, title, lang, cc, platform, launch)` main.py:3735 | src/api.ts:79 | files, network | plugin | Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). |
| `lookup_store_app(id_or_url, lang, cc)` main.py:3880 | src/api.ts:118 | files, network, timers | plugin | Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). |
| `set_match(game_appid, store_appid, name, year, source, provider)` main.py:3931 | src/api.ts:123 | files | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `blank_match(game_appid)` main.py:3960 | src/api.ts:142 | files | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `clear_match(game_appid)` main.py:3975 | src/api.ts:136 | files | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `clear_cache()` main.py:3986 | src/api.ts:43 | files | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `get_backend_info()` main.py:3989 | src/api.ts:151 | computation | plugin | Pure logic: port it to TypeScript in the plugin (no permission needed). |
| `get_settings()` main.py:4012 | src/api.ts:37, src/i18n/index.ts:43 | files | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `clear_igdb_credentials()` main.py:4078 | src/api.ts:171 | files | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `set_settings(settings)` main.py:4166 | src/api.ts:39 | files | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |
| `test_video(appid)` main.py:4223 | src/api.ts:182 | network, timers | plugin | Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). |
| `check_update(beta)` main.py:4318 | src/api.ts:52 | files, network, plugin data | plugin | Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). |
| `list_releases()` main.py:4378 | src/api.ts:54 | files, network, plugin data | plugin | Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). |
| `prepare_update(tag)` main.py:4413 | src/api.ts:56 | files, network, plugin data | plugin | Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). |
| `get_patch_notes(version)` main.py:4446 | src/api.ts:58 | files, plugin data | plugin | Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. |

Lifecycle:

- `_main` (main.py:2568; files) → the plugin's `activate` (5 s) and timers; `contributes.background: true` keeps it running
- `_unload` (main.py:2598) → `deactivate` (2 s)
- `_uninstall` (main.py:2601) → nothing: hostd deletes the plugin's data on uninstall

Hosts the backend contacted (add them to `network` when you port the code that needs them): `api.github.com`, `api.igdb.com`, `api.steampowered.com`, `cdn.akamai.steamstatic.com`, `clan.akamai.steamstatic.com`, `github.com`, `hasheous.org`, `id.twitch.tv`, `images.igdb.com`, `store.steampowered.com`, `video.akamai.steamstatic.com`, `www.perfectly-nintendo.com`.

## Constructs

### Plugin entry (definePlugin)

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `content` | 1 | src/index.tsx:7 | the panel "main" (Bathysphere Home, the overlay and the phone; also a Quick Access tab with --qam) | high |
| `definePlugin` | 1 | src/index.tsx:7 | Bathysphere definePlugin in src/main.tsx: activate runs the Decky callback, panel "main" draws `content`, deactivate calls onDismount | high |
| `icon` | 1 | src/index.tsx:7 | a React icon cannot be a manifest icon: the manifest icon is a PNG/JPEG/WebP under assets/ (see the Manifest section) | low |
| `onDismount` | 1 | src/index.tsx:7 | deactivate (2 s timeout) | high |
| `titleView` | 1 | src/index.tsx:7 | the panel title "EnhancedGV" | high |

### @decky/ui components

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `ButtonItem` | 19 | src/components/QuickAccessSettings.tsx:252, src/components/QuickAccessSettings.tsx:271, src/components/QuickAccessSettings.tsx:286 (+16) | Button: a button labelled with its children; Decky's `label` and `description` become caption texts Props left out: `layout` ×19 (Bathysphere lays controls out itself). | high |
| `DialogButton` | 4 | src/components/NewsSection.tsx:58, src/components/SectionsModal.tsx:105, src/components/VersionPickerModal.tsx:95 (+1) | Button: a button labelled with its children Props left out: `style` ×3 (no inline styles). | high |
| `DialogButton` | 3 | src/components/MediaGallery.tsx:634, src/components/NewsSection.tsx:90, src/components/ReviewsSection.tsx:269 | kept as <DialogButton> for the compatibility runtime (it has spread props, so the codemod cannot map them): a button labelled with its children | medium |
| `DropdownItem` | 1 | src/components/QuickAccessSettings.tsx:766 | Select: a select; options keep Decky's `data` (non-string data is matched by position) | high |
| `Focusable` | 7 | src/components/NewsSection.tsx:88, src/components/SectionsModal.tsx:90, src/components/StorePanel.tsx:272 (+4) | Column: a column (a row with flow-children="horizontal"); focus moves between the controls inside it Props left out: `ref` ×4 (no Bathysphere equivalent), `style` ×7 (no inline styles). | medium |
| `Focusable` | 4 | src/components/MediaGallery.tsx:592, src/components/ReviewsSection.tsx:263, src/components/SectionsModal.tsx:97 (+1) | Row: a row (flow-children="horizontal") Props left out: `flow-children` ×4 (rows and columns set the direction), `ref` (no Bathysphere equivalent), `style` ×4 (no inline styles). | medium |
| `Focusable` | 6 | src/components/CollapsibleSection.tsx:25, src/components/FocusableBlocks.tsx:17, src/components/MediaGallery.tsx:458 (+3) | kept as <Focusable> for the compatibility runtime (it has spread props, so the codemod cannot map them): a column (a row with flow-children="horizontal"); focus moves between the controls inside it | medium |
| `Focusable` | 1 | src/components/FeaturesSection.tsx:79 | Card: a card that takes A (a Bathysphere card cannot hold controls: if it does, the card's onClick is dropped) Props left out: `style` (no inline styles). | low |
| `ModalRoot` | 6 | src/components/FullStoreModal.tsx:16, src/components/NewsSection.tsx:48, src/components/PatchNotesModal.tsx:63 (+3) | its children (the modal is the Bathysphere modal) (drawn by the compatibility runtime, src/decky/ui.ts) | medium |
| `PanelSection` | 8 | src/components/QuickAccessSettings.tsx:250, src/components/QuickAccessSettings.tsx:684, src/components/QuickAccessSettings.tsx:694 (+5) | Section: a section; `spinner` becomes a busy progress bar at its top | high |
| `PanelSectionRow` | 40 | src/components/QuickAccessSettings.tsx:251, src/components/QuickAccessSettings.tsx:256, src/components/QuickAccessSettings.tsx:270 (+37) | its children (rows are implicit: its children go straight into the section) | high |
| `TextField` | 3 | src/components/QuickAccessSettings.tsx:278, src/components/QuickAccessSettings.tsx:463, src/components/QuickAccessSettings.tsx:470 | TextField: a text field; Decky's onChange(event) is adapted to onChange(value) | high |
| `ToggleField` | 3 | src/components/QuickAccessSettings.tsx:794, src/components/QuickAccessSettings.tsx:827, src/components/QuickAccessSettings.tsx:882 | Toggle: a toggle: `checked` → `value` | high |

### DOM elements and styling

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `<div>` | 88 | src/components/CollapsibleSection.tsx:58, src/components/DeckCompatBadge.tsx:53, src/components/DescriptionSection.tsx:30 (+14) | its children (a text when it holds only text; a row when display: flex) (the compatibility runtime decides at render time) | low |
| `<img>` | 3 | src/components/MediaGallery.tsx:508, src/components/StorePanel.tsx:451 | image (asset:, https: on media hosts, or data: sources only) (the compatibility runtime decides at render time) | medium |
| `<li>` | 1 | src/components/DeckCompatBadge.tsx:102 | list item (the compatibility runtime decides at render time) | medium |
| `<span>` | 41 | src/components/CollapsibleSection.tsx:50, src/components/DeckCompatBadge.tsx:68, src/components/FeaturesSection.tsx:10 (+8) | text (the compatibility runtime decides at render time) | medium |
| `<style>` | 4 | src/components/DescriptionSection.tsx:31, src/components/NewsSection.tsx:49, src/components/SkeletonPanel.tsx:38 | not drawn: there is no CSS (the compatibility runtime decides at render time) | none |
| `<ul>` | 1 | src/components/DeckCompatBadge.tsx:98 | list (the compatibility runtime decides at render time) | medium |
| `<video>` | 1 | src/components/MediaGallery.tsx:491 | not drawn: use the video node (SPEC §6.1, @steam-media sources) (the compatibility runtime decides at render time) | none |
| `className=` | 3 | src/components/FocusableBlocks.tsx:259, src/components/SkeletonPanel.tsx:28, src/index.tsx:17 | ignored: renderers style nodes themselves | low |
| `dangerouslySetInnerHTML=` | 2 | src/components/FeaturesSection.tsx:119, src/components/FocusableBlocks.tsx:261 | richText: the host sanitises the HTML (SPEC §6.4) | medium |
| `style=` | 153 | src/components/CollapsibleSection.tsx:24, src/components/DeckCompatBadge.tsx:54, src/components/DescriptionSection.tsx:37 (+14) | ignored, except `display: none` (hides the element) and `display: flex` (a row) | low |

### React

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `useCallback` | 1 | src/components/MediaGallery.tsx:1 | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |
| `useEffect` | 11 | src/components/FocusableBlocks.tsx:1, src/components/MediaGallery.tsx:1, src/components/PatchNotesModal.tsx:1 (+8) | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |
| `useLayoutEffect` | 2 | src/components/MediaGallery.tsx:1, src/components/StorePanel.tsx:1 | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |
| `useMemo` | 4 | src/components/FocusableBlocks.tsx:1, src/components/MediaGallery.tsx:1, src/components/ReviewsSection.tsx:1 (+1) | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |
| `useQuickAccessVisible` | 1 | src/components/QuickAccessSettings.tsx:523 | always true: a surface renders only while it is open | medium |
| `useReducer` | 1 | src/patchLibraryApp.tsx:4 | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |
| `useRef` | 5 | src/components/FocusableBlocks.tsx:1, src/components/MediaGallery.tsx:1, src/components/QuickAccessSettings.tsx:1 (+2) | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |
| `useState` | 12 | src/components/CollapsibleSection.tsx:1, src/components/FocusableBlocks.tsx:1, src/components/MediaGallery.tsx:1 (+9) | the compatibility runtime's hook (state per component position, effects after the tree is built, whole-surface re-render on change) | medium |

### Python backend calls

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `call("get_settings")` | 1 | src/i18n/index.ts:43 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("blank_match")` | 1 | src/api.ts:142 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("check_update")` | 1 | src/api.ts:52 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("clear_cache")` | 1 | src/api.ts:43 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("clear_igdb_credentials")` | 1 | src/api.ts:171 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("clear_match")` | 1 | src/api.ts:136 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("get_all")` | 1 | src/api.ts:17 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("get_all_provider")` | 1 | src/api.ts:32 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("get_appdetails")` | 1 | src/api.ts:26 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("get_backend_info")` | 1 | src/api.ts:151 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("get_patch_notes")` | 1 | src/api.ts:58 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("get_reviews_list")` | 1 | src/api.ts:47 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("get_settings")` | 1 | src/api.ts:37 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("list_releases")` | 1 | src/api.ts:54 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("lookup_store_app")` | 1 | src/api.ts:118 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("prepare_update")` | 1 | src/api.ts:56 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("resolve_game")` | 1 | src/api.ts:79 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("set_match")` | 1 | src/api.ts:123 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("set_settings")` | 1 | src/api.ts:39 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("test_igdb")` | 1 | src/api.ts:167 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |
| `callable("test_video")` | 1 | src/api.ts:182 | a stub in src/decky/backend.ts (rejects with ENOTSUP until ported) | none |

### Toasts, modals and dialogs

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `showModal(<custom>)` | 8 | src/components/NewsSection.tsx:93, src/components/NewsSection.tsx:94, src/components/QuickAccessSettings.tsx:252 (+5) | a Bathysphere modal over the current surface (ui.modal.open) drawing the element; it gets closeModal | medium |
| `toaster.toast` | 1 | src/components/QuickAccessSettings.tsx:870 | host.toasts.show({title, body, durationMs}) (1/s, 10/min; title ≤ 64 and body ≤ 300 chars, icons and click handlers are not shown) | high |

### Navigation and routes

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `Navigation.NavigateToExternalWeb` | 1 | src/nav.ts:14 | host.ui.openUrl(url): the host's open-URL sheet (https only, within 2 s of a press) | high |

### Steam client

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `SteamClient.Apps.RegisterForAppDetails` | 1 | src/identity.ts:67 | host.steam.apps.details(appid) once, adapted to Steam's field names (unAppID, strDisplayName, iInstallFolder, …); later changes are not reported | medium |

### Steam internals (L3-only)

Decky plugins reach into Steam's own code (webpack modules, React trees, the router, CSS classes). In Bathysphere that is L3-only: the host's shim-l3 owns the few quarantined points (game-page section, Quick Access tab, library context menu) and draws the plugin's own trees there, health-gated per Steam build (SPEC §7.3). The last column is the closest contribution, or "not supported".

| Construct | Count | Where | In Bathysphere | Closest contribution |
|---|---|---|---|---|
| `routerHook.addGlobalComponent("EnhancedGVPortal")` | 1 | src/patchLibraryApp.tsx:447 | not mounted: components inside Steam are L3-only | gamePageSections |
| `routerHook.addPatch("/library/app/:appid")` | 1 | src/patchLibraryApp.tsx:458 | does nothing: patching Steam's pages is L3-only | gamePageSections |
| `staticClasses.*` | 1 | src/index.tsx:17 | empty strings: Steam's CSS class maps are L3-only (renderers style Bathysphere nodes themselves) | not supported |

### Network

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `fetch` | 2 | src/dashPlayer.ts:115, src/dashPlayer.ts:205 | host.net.fetch (the URL is computed: add its host to manifest network by hand) | medium |

### Browser APIs

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `AbortController` | 1 | src/dashPlayer.ts:114 | dkAbortController: a stand-in: requests cannot be cancelled, they time out | low |
| `cancelAnimationFrame` | 2 | src/components/StorePanel.tsx:193 | dkCancelAnimationFrame: clearTimeout | medium |
| `document` | 4 | src/components/QuickAccessSettings.tsx:135, src/diag.ts:235, src/patchLibraryApp.tsx:468 | dkDocument: a stand-in `document`: queries find nothing, created elements are never drawn | none |
| `Intl` | 1 | src/components/ReviewModal.tsx:21 | dkIntl: a tiny stand-in (the runtime has no Intl): use the `date` and `number` UI props, which the host formats in the user's locale | low |
| `MutationObserver` | 2 | src/hostReattach.ts:27 | dkMutationObserver: observes nothing (there is no DOM) | none |
| `navigator` | 2 | src/lang.ts:82 | dkNavigator: a stand-in `navigator` (clipboard.writeText → host.clipboard.write) | low |
| `requestAnimationFrame` | 2 | src/components/StorePanel.tsx:191 | dkRequestAnimationFrame: a 16 ms timer | medium |
| `window` | 10 | src/components/FocusableBlocks.tsx:199, src/components/QuickAccessSettings.tsx:668, src/dashPlayer.ts:105 (+6) | dkWindow: a stand-in `window`: the runtime's globals and the stand-ins below; DOM members are undefined | low |

### Dependencies, icons and assets

| Construct | Count | Where | In Bathysphere | Confidence |
|---|---|---|---|---|
| `FaChevronDown (react-icons)` | 1 | src/components/CollapsibleSection.tsx:4 | as an `icon` prop: "chevron-down" (SPEC §6.7); as an element: nothing | medium |
| `FaChevronRight (react-icons)` | 1 | src/components/CollapsibleSection.tsx:4 | as an `icon` prop: "chevron-right" (SPEC §6.7); as an element: nothing | medium |
| `FaPlay (react-icons)` | 1 | src/components/MediaGallery.tsx:5 | as an `icon` prop: "play" (SPEC §6.7); as an element: nothing | medium |
| `FaStore (react-icons)` | 1 | src/index.tsx:3 | nothing: no matching icon name (SPEC §6.7 has a fixed set) | low |
| `FaThumbsDown (react-icons)` | 2 | src/components/ReviewModal.tsx:2, src/components/ReviewsSection.tsx:3 | as an `icon` prop: "thumbs-down" (SPEC §6.7); as an element: nothing | medium |
| `FaThumbsUp (react-icons)` | 2 | src/components/ReviewModal.tsx:2, src/components/ReviewsSection.tsx:3 | as an `icon` prop: "thumbs-up" (SPEC §6.7); as an element: nothing | medium |
| `FaVolumeMute (react-icons)` | 1 | src/components/MediaGallery.tsx:5 | as an `icon` prop: "mute" (SPEC §6.7); as an element: nothing | medium |

## TODO

1. [ ] Choose the plugin id (reverse-DNS of a domain or repository you control; pass --id)
2. [ ] Port the Python method blank_match() (main.py:3960): Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. (src/api.ts:142)
3. [ ] Port the Python method check_update() (main.py:4318): Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). (src/api.ts:52)
4. [ ] Port the Python method clear_cache() (main.py:3986): Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. (src/api.ts:43)
5. [ ] Port the Python method clear_igdb_credentials() (main.py:4078): Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. (src/api.ts:171)
6. [ ] Port the Python method clear_match() (main.py:3975): Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. (src/api.ts:136)
7. [ ] Port the Python method get_all() (main.py:2942): Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). (src/api.ts:17)
8. [ ] Port the Python method get_all_provider() (main.py:3424): Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). (src/api.ts:32)
9. [ ] Port the Python method get_appdetails() (main.py:2678): Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). (src/api.ts:26)
10. [ ] Port the Python method get_backend_info() (main.py:3989): Pure logic: port it to TypeScript in the plugin (no permission needed). (src/api.ts:151)
11. [ ] Port the Python method get_patch_notes() (main.py:4446): Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. (src/api.ts:58)
12. [ ] Port the Python method get_reviews_list() (main.py:2793): Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). (src/api.ts:47)
13. [ ] Port the Python method get_settings() (main.py:4012): Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. (src/api.ts:37)
14. [ ] Port the Python method list_releases() (main.py:4378): Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). (src/api.ts:54)
15. [ ] Port the Python method lookup_store_app() (main.py:3880): Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). (src/api.ts:118)
16. [ ] Port the Python method prepare_update() (main.py:4413): Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). (src/api.ts:56)
17. [ ] Port the Python method resolve_game() (main.py:3735): Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). (src/api.ts:79)
18. [ ] Port the Python method set_match() (main.py:3931): Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. (src/api.ts:123)
19. [ ] Port the Python method set_settings() (main.py:4166): Files: the plugin's own files/ directory (host.fs, permission files.plugin), declared home files (homeRead, fs.home.read, read-only) or host.storage. (src/api.ts:39)
20. [ ] Port the Python method test_igdb() (main.py:3503): Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). (src/api.ts:167)
21. [ ] Port the Python method test_video() (main.py:4223): Network: port it to TypeScript with host.net.fetch (https only; add the hosts to manifest network, SPEC §5.4). (src/api.ts:182)
22. [ ] Remove the MutationObserver uses (there is no MutationObserver in the sandbox) (src/hostReattach.ts:27)
23. [ ] Remove the document uses (there is no document in the sandbox) (src/patchLibraryApp.tsx:468, src/components/QuickAccessSettings.tsx:135 (+1))
24. [ ] Replace the /library/app/:appid patch with a gamePageSections contribution (shim-l3 draws your tree on Steam's page and in Home) (src/patchLibraryApp.tsx:458)
25. [ ] Replace the global component with a gamePageSections contribution (src/patchLibraryApp.tsx:447)
26. [ ] Add the host(s) fetch contacts to manifest `network` (the URL is built at run time) (src/dashPlayer.ts:115, src/dashPlayer.ts:205)
27. [ ] Remove the AbortController uses (there is no AbortController in the sandbox) (src/dashPlayer.ts:114)
28. [ ] Remove the Intl uses (there is no Intl in the sandbox) (src/components/ReviewModal.tsx:21)
29. [ ] Remove the navigator uses (there is no navigator in the sandbox) (src/lang.ts:82)
30. [ ] Remove the window uses (there is no window in the sandbox) (src/patchLibraryApp.tsx:192, src/components/QuickAccessSettings.tsx:668 (+7))
31. [ ] Add a square PNG icon under assets/ and set manifest icon
32. [ ] Add the hosts of the fetch calls with computed URLs to manifest network
33. [ ] Port the converted React components (src/ported/) to plain Bathysphere render functions over module state, then delete src/decky/ (see How the port works)
34. [ ] Write tests for what you port (test/main.test.ts only checks that every panel renders)

## Files

Generated: `.gitignore`, `BATHYSPHERE-PORT.md`, `CHANGELOG.md`, `LICENSE`, `bathysphere-port.json`, `manifest.json`, `package.json`, `src/decky/api.ts`, `src/decky/backend.ts`, `src/decky/callable.ts`, `src/decky/compat.ts`, `src/decky/dom.ts`, `src/decky/features/openurl.ts`, `src/decky/features/steam-apps.ts`, `src/decky/features/toasts.ts`, `src/decky/icons.ts`, `src/decky/missing.ts`, `src/decky/steam.ts`, `src/decky/ui.ts`, `src/main.tsx`, `test/main.test.ts`, `test/tsconfig.json`, `tsconfig.json`.

Converted:

- `src/api.ts` → `src/ported/api.ts`
- `src/components/CollapsibleSection.tsx` → `src/ported/components/CollapsibleSection.tsx`
- `src/components/DeckCompatBadge.tsx` → `src/ported/components/DeckCompatBadge.tsx`
- `src/components/DescriptionSection.tsx` → `src/ported/components/DescriptionSection.tsx`
- `src/components/FeaturesSection.tsx` → `src/ported/components/FeaturesSection.tsx`
- `src/components/FocusableBlocks.tsx` → `src/ported/components/FocusableBlocks.tsx`
- `src/components/FullStoreModal.tsx` → `src/ported/components/FullStoreModal.tsx`
- `src/components/MediaGallery.tsx` → `src/ported/components/MediaGallery.tsx`
- `src/components/NewsSection.tsx` → `src/ported/components/NewsSection.tsx`
- `src/components/PatchNotesModal.tsx` → `src/ported/components/PatchNotesModal.tsx`
- `src/components/QuickAccessSettings.tsx` → `src/ported/components/QuickAccessSettings.tsx`
- `src/components/ReviewModal.tsx` → `src/ported/components/ReviewModal.tsx`
- `src/components/ReviewsSection.tsx` → `src/ported/components/ReviewsSection.tsx`
- `src/components/SectionsModal.tsx` → `src/ported/components/SectionsModal.tsx`
- `src/components/SkeletonPanel.tsx` → `src/ported/components/SkeletonPanel.tsx`
- `src/components/StorePanel.tsx` → `src/ported/components/StorePanel.tsx`
- `src/components/VersionPickerModal.tsx` → `src/ported/components/VersionPickerModal.tsx`
- `src/dashPlayer.ts` → `src/ported/dashPlayer.ts`
- `src/diag.ts` → `src/ported/diag.ts`
- `src/earlyNav.ts` → `src/ported/earlyNav.ts`
- `src/focus.ts` → `src/ported/focus.ts`
- `src/hooks/useAppData.ts` → `src/ported/hooks/useAppData.ts`
- `src/hooks/useResolvedGame.ts` → `src/ported/hooks/useResolvedGame.ts`
- `src/hostReattach.ts` → `src/ported/hostReattach.ts`
- `src/i18n/en.ts` → `src/ported/i18n/en.ts`
- `src/i18n/index.ts` → `src/ported/i18n/index.ts`
- `src/i18n/pt-BR.ts` → `src/ported/i18n/pt-BR.ts`
- `src/identity.ts` → `src/ported/identity.ts`
- `src/index.tsx` → `src/ported/index.tsx`
- `src/lang.ts` → `src/ported/lang.ts`
- `src/matches.ts` → `src/ported/matches.ts`
- `src/nav.ts` → `src/ported/nav.ts`
- `src/navBridge.ts` → `src/ported/navBridge.ts`
- `src/patchLibraryApp.tsx` → `src/ported/patchLibraryApp.tsx`
- `src/providers.ts` → `src/ported/providers.ts`
- `src/releaseShortList.ts` → `src/ported/releaseShortList.ts`
- `src/types.ts` → `src/ported/types.ts`
- `src/updater.ts` → `src/ported/updater.ts`
