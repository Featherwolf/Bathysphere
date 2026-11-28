<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# @bathysphere/shim-l3

The L3 points of SPEC v1.1 §7.3, injected into Steam's SharedJSContext over CDP by hostd, after
the L2 shim (`packages/shim`), and only while `layers.l3` is on and L3 is healthy:

- the **game-page section**: one host container before the visible page anchor, one sub-slot per
  plugin (each with its own error boundary), inside Steam's focus tree;
- the **Quick Access tab**: Bathysphere tabs in Steam's Quick Access menu, added by one
  chain-safe wrapper;
- **library context-menu entries** (`menu.run`);
- **theme tokens** for the renderer, from Steam's own styles (semantic tokens only).

Plugin trees are drawn inside Steam by `@bathysphere/renderer` (bundled) with Steam's own
`Focusable`, `DialogButton`, `TextField` and modal manager around it, so Steam's gamepad
navigation, legends and on-screen keyboard work in them. Nothing here is a plugin API: plugins
never see shim-l3, only their trees on more surfaces.

Quarantined and health-gated: every point self-tests and reports `l3.health {point, ok, reason?}`;
a failing point unmounts itself, hostd pauses it, and its surfaces fall back to L1.

## Injection contract (hostd)

`dist/shim-l3.js` is one `Runtime.evaluate` expression (`returnByValue: true`) evaluating to a
status string, after `shim.js` of the same injection:

| placeholder | replaced by | occurrences |
|---|---|---|
| `"__BATHYS_SHIM_NONCE__"` | the injection's nonce, as a JSON string (64 hex digits) | exactly 1 |
| `"__BATHYS_L3_BOOT__"` | the boot object `{clstamp, bundler, pack}` as JSON | exactly 1 |

The binding placeholder is absent (shim-l3 never calls the binding). `dist/shim-l3.meta.json`
records size, sha256 and the placeholders. The build (`scripts/build.mjs`) checks the
placeholders and compiles the result as is and with sample values.

- **boot**: strictly `{clstamp: "<digits>", bundler: "webpack"|"vite", pack}`; `pack` is a
  `bathysphere.l3-anchors/1` pack (anchors/README.md) or a list of them. Among valid packs that
  apply (bundler, CLSTAMP range) the highest `version` of exactly one `id` is used.
- **status**: `bathysphere shim-l3 0.1.0: started`, or `inert: no nonce` /
  `inert: no shim for this injection` (nothing else happens then).
- **port**: shim.js took the binding off `window`, so shim-l3 asks the live shim of its
  injection for a port: `window.dispatchEvent(new CustomEvent("bathysphere-shim", {detail: {v: 1,
  kind: "attach", tag, accept(port)}}))`, `tag` = FNV-1a (32-bit, hex) of the nonce, never the
  nonce. The port sends only the §7.1 L3 ops; it closes when the shim stops, is replaced, or a
  later shim-l3 attaches, and shim-l3 then tears everything down (restores what it wrapped,
  unmounts, revokes blob URLs). Nothing of shim-l3 is left on `window`.

Ops used (§7.1, shapes as §8.2): `l3.health`, `surface.open {plugin, surface:
"gamePageSection"|"quickAccessTab", id, ctx}` -> `{inst, tree}`, `surface.close`, `ui.event`,
`ui.setting`, `link.open`, `dialog.answer`, `menu.run {plugin, id, ctx: {appid}}`,
`media.get {plugin, url}` -> `{mime, data}`, `plugin.instructions`. Pushes handled: `l3.mounts`,
`surface.tree` (surfaces and modals), `modal.open`, `modal.closed`, `dialog.open`, `dialog.closed`.

## The anchor pack at runtime (both bundler eras)

`src/resolver.ts` applies the rules of `anchors/README.md` to live values. Markers (strings,
`contains`, props, and their negations) are matched on tokens, the same way compat-ci matches
them: decoded string values (every quoting and escape, template text around `${}`) and identifier
tokens outside strings, comments and regex literals (`src/tokens.ts`). Nothing from a pack is ever
compiled or evaluated.

| era | units | values |
|---|---|---|
| webpack | each module factory of `webpackChunksteamui` (`String(factory)`), reached by pushing a probe chunk that captures `__webpack_require__` (`.m`, `.c`) and is taken out again | the module's exports and each exported value (from `.c`, or `__webpack_require__(id)` for a module not run yet) |
| Vite | every chunk of the page's module graph: module scripts, modulepreloads, their static imports, every chunk a chunk names (`__vite__mapDeps`, `import()`); text fetched from its own URL | `import(<same URL>)` of loaded chunks only (already evaluated); exported rolldown/esbuild CommonJS wrappers are called for their `module.exports` (React is reached this way) |

A Vite chunk counts as loaded when a module script or modulepreload names it, a loaded chunk
imports it statically, or it is a chunk of the graph the browser fetched as a script or preload
(Resource Timing `initiatorType` script/link; shim-l3's own fetches do not count). A lazy chunk is
scanned as text and never imported; a script the graph does not name (a classic script, a worker,
a worklet) is never imported.

Kinds: `module`, `component` (`reach: module`: an exported value whose `toString()`, or that of
its `.type`, `.render`, `.prototype.render`, holds the markers and whose kind is in `types`;
`reach: live`: a matcher applied on the page), `export` (object/class shape, `notMembers`,
extra strings in the class's source or, for a live instance, its methods), `cssClass`
(`classMap` from an exported class map with every key; `cssModule`/`global` in the selectors of
the page's stylesheets, through CSSOM), `route` (path segments, matched after any basename),
`domAnchor` (resolved by the game-page point). Cardinality is one everywhere: exactly one
distinct value, else `missing` or `ambiguous` (an ES-interop namespace whose `default` is the
other match counts once). A lookup whose dependency failed is `blocked`. A pack point is ok when
none of its lookups failed.

## Points

### Game-page section (`gamePage`)

- The anchor is found with the pack: `gamePage.containerClass` elements, the `gamePage.overview`
  component (live matcher) above them, the fiber carrying `gamePage.anchor`'s prop, its host
  element; only visible pages count (Steam keeps old pages mounted). Exactly one anchor on a
  game-page route within 3 s, or the point fails.
- One host container is inserted before it (outside Steam's render: work is deferred off the
  render stack; Steam's router and render are never patched). It holds its own React root
  (Steam's React, `core.reactDomClient`'s `createRoot`) with Steam's contexts re-provided from the
  anchor's fiber, so Steam's `Focusable` nests in the page's focus tree. One sub-slot per plugin,
  each in an error boundary (a crashing plugin shows "paused on this Steam build" and the others
  keep working).
- The route's appid must match the page's (`overview.appid`), else the point fails.
- Before the sandbox answers, each sub-slot shows a placeholder with one focus stop.
- Page rebuilds: the host's ancestors are watched; the same host (still mounted, same renderer
  element) goes back before the rebuilt page's anchor within 2 s; more than 3 failed reattaches
  in 30 s fail the point.
- Early presses: a D-pad press that crossed the not-yet-existing slot within 2.5 s of entering
  the page is replayed into it once a section's node is connected.
- Focus: Steam's nav moves in and out of the slot; inside, directions move between the renderer's
  stops and are consumed only when focus moved, so at an edge Steam's nav takes over (entering
  from below lands on the last stop). A/B/X/Y/bumpers map to the renderer; legends come from it.
  A on a text field opens Steam's `TextField` in Steam's modal (the on-screen keyboard works only
  there) and sends `onChange`/`onSubmit`. DOM focus stays on Steam's Focusable: the renderer runs
  with `domFocus: false` and never focuses its stops. (It used to, on every re-render: the restored
  stop took DOM focus, its `tabindex` was then removed, the browser blurred it to `<body>`, the slot
  dropped its focused state and Steam's nav was left on a node with no visible focus, so a plugin
  that updates its tree while the user is in the slot made the D-pad appear dead.)
- Self-tests after mount: the captured nav node has a child inside the slot; `elementFromPoint` at
  the slot's centre hits the slot (once on screen) and the centres of the elements before it (Play)
  do not hit the slot.

### Quick Access tab (`quickAccessTab`)

One wrapper on the Quick Access renderer's memo `type` (`qam.browserView`/`qam.embedded`;
on Vite they are not exported, so the type is found on the live page with the same matcher). The
wrapper calls the previous `type` (chain-safe: another mod's wrapper stays in the chain) and adds
one tab per mount to the tabs host's `tabs` prop (`qam.tabsHost` matcher), key
`bathysphere-l3:<plugin>:<id>`. The surface opens while the tab is selected and the menu visible,
and closes otherwise. On teardown the previous `type` is restored. Self-test: when the menu renders
3 times in a row, with our tabs to add, and the tabs host is not in its output, the point pauses
("the Quick Access tabs host (qam.tabsHost) was not found in the menu's render") so its tabs fall back
to L1 instead of the point staying healthy while drawing nothing.

### Library context menu (`contextMenu`)

The library app context menu class (`contextMenu.libraryApp`, live) gets one chain-safe wrapper
on `prototype.render` that appends `contextMenu.menuItem` entries; selecting one sends `menu.run`
with the app's appid. Restored on teardown.

### Theme tokens

`--bs-*` semantic tokens only (`src/theme.ts`): text colour and font from the page,
`DialogButton` and `gpfocus` surfaces/focus colour from Steam's own classes (pack `themes`
lookups). A failing `themes` point is a degraded note on `resolver`, not a failure (themes are no
L3 point in v1.1).

### Media

`@steam-media` URLs are used directly; `asset:`, `data-sha256:` and other remote URLs come from
hostd with `media.get` (at most 4 in flight, 400 per plugin; PNG, WebP and JPEG only; base64
checked) as `blob:` URLs, revoked when the plugin's last surface closes. The `media` point reports
whether blob URLs can be made.

### Health

Points: `resolver` (boot, bundler/CLSTAMP match, pack choice, module system, `core.react`, the
GamepadButton/vgp contract, degraded notes), `gamePage`, `quickAccessTab`, `contextMenu`, `media`.
A report is sent when it changes; a failure is final for the injection.

## Deviations from SPEC v1.1 and needed changes elsewhere

- **Pack format.** SPEC §7.3 and hostd (`crates/bathys-hostd/src/steam/l3.rs`) use
  `bathysphere.l3-datapack/1` (`{schema, steamui, symbols}`); compat-ci owns and ships
  `bathysphere.l3-anchors/1` (anchors/README.md), which is what shim-l3 resolves. hostd hands a
  datapack/1 pack today, which shim-l3 refuses (`resolver` fails with the pack problem).
- **Needed pack change (compat-ci):** a `core.reactDomClient` lookup (react-dom/client's exports
  with `createRoot`/`hydrateRoot`, `reach: module`) in `gamePageSection`. Without it the game-page
  point fails with that reason (the slot needs its own root; `createPortal` into Steam's tree would
  render during Steam's render). The tests add it (`test/browser/packs.ts`).
- **Vite `[[Scopes]]` reach.** Values only module scope reaches (the README's scope reach, read by
  hostd over CDP) are invisible to page code and SPEC v1.1 has no op to ask hostd for them; such a
  component is matched on the live page instead (`via: live-fallback`, a degraded note).
- **Settings and secrets.** No op gives shim-l3 a setting's descriptor or value, so `setting`
  nodes are host lines "Change this in Bathysphere Home"; `textField {secret}` is the host line
  "Enter this in Bathysphere Home" (one readable stop each, so no focusable content disappears).
- **No clipboard op** for the shim: `code` nodes have no Copy button here.

## Tests

`npm test -w @bathysphere/shim-l3` builds, typechecks, bundles the tests and runs them.

- Unit (`node:test`, `test/*.test.ts`): pack validation (shipped packs; 5000 mutants with the same
  verdict as compat-ci's validator, run through python3 when present), CSS-module class hashes
  (README examples, compat-ci's xxh.py), `applies`/`choosePack`; the lexer; the resolver against
  synthetic webpack and Vite registries built from the packs' own markers (missing, ambiguous,
  re-exports, `notMembers`, `types`, dependencies, lazy chunks, CommonJS wrappers, scripts outside
  the graph); preprocessing against the headless renderer's stop ids; health, media, boot, and the
  port through the real L2 shim.
- Real Steam files (`test/steamui.test.ts`, `test/browser/steamui-css.test.ts`): set
  `BATHYS_STEAMTRACKING` to a SteamTracking clone holding the packs' `verified` commits (a shallow
  partial clone is enough). Files are read through git plumbing as data, network fetches blocked;
  nothing from them is evaluated. Checks: units holding each lookup's markers include the unit
  compat-ci resolved it to; class maps give compat-ci's class; Vite exports, CommonJS wrappers and
  chunk references; stylesheet classes through CSSOM in a blank page. Skipped without the clone.
- Browser (Playwright, `test/browser/*.test.ts`): a fake webpack-era SharedJSContext (real
  React 19.1.1, a webpack registry, a Steam-like FocusNavNode tree) and the same app as a Vite-era
  page with real ES module chunks; the real L2 shim and shim-l3 injected over CDP as hostd does.
  Covered: health of every point, slot placement, focus in and out of the slot, A and the
  TextField modal, rebuild reattach, leaving the page, early-press replay, each failing self-test,
  Quick Access open/close/teardown, context menu, re-injection, boot and build mismatches.
  `test/browser/isolation.test.ts`: a lookup that fails (the Quick Access tabs host, the menu item
  class, the game page's overview) pauses only its point while the others report healthy and work;
  the slot never covers Play at 1280x800 and 1920x1200 with a tall tree, scrolled or not; a held
  D-pad at 50 ms through the slot both ways with tree pushes landing mid-sequence (no trap, focus kept
  by key) and no ghost ring after leaving from any kind of stop.
  Screenshots go to `.test-out/` at deviceScaleFactor 1.

`npm run lint` runs compat-ci's shim lint over this package (report-only).

## Licence

GPL-2.0-or-later (LICENSE). Parts are adapted from EnhancedGV (BSD-3-Clause); NOTICE lists them and
the bundled MIT code.
