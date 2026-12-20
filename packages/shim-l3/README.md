<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# @bathysphere/shim-l3

The L3 points of SPEC v1.1 §7.3, injected into Steam's SharedJSContext over CDP by hostd, after
the L2 shim (`packages/shim`), and only while `layers.l3` is on and L3 is healthy:

- the **game-page section**: one host container before the visible page anchor, one sub-slot per
  plugin (each with its own error boundary), inside Steam's focus tree;
- the **Quick Access tab**: one Bathysphere tab in Steam's Quick Access menu, added by one
  chain-safe wrapper, that lists the plugins with a Quick Access panel;
- **library context-menu entries** (`menu.run`);
- **route pages**: a plugin's `contributes.routes` entry as a full page in Steam's main window,
  at `/bathysphere/<plugin id>/<route id>`, under a bar the host draws;
- **theme tokens** for the renderer, from Steam's own styles (semantic tokens only);
- **element trees** (SPEC §6.8, §6.9) in those slots, the tab and pages: a Decky fork's own elements, Steam's
  components, its CSS and modals, while the `elements` point is healthy (test packs only until the paint budget and frame backstop).

Plugin trees are drawn inside Steam by `@bathysphere/renderer` (bundled) with Steam's own
`Focusable`, `DialogButton`, `TextField` and modal manager around it, so Steam's gamepad
navigation, legends and on-screen keyboard work in them. Nothing here is a plugin API: plugins
never see shim-l3, only their trees on more surfaces.

Quarantined and health-gated: every point self-tests and reports `l3.health {point, ok, reason?}`;
a failing point unmounts itself, hostd pauses it, and its surfaces fall back to L1.

## Injection contract (hostd)

`dist/shim-l3.js` is one classic-script expression without placeholders. hostd evaluates it with
`returnByValue: false`, after `shim.js` of the same injection, and gets shim-l3's start function;
nothing runs yet and nothing is added to `window`. hostd then starts it through the L2 shim's
handler:

```
Runtime.callFunctionOn {objectId: <the shim's handler>,
  functionDeclaration: "function(start, boot){return start(this.l3port(), boot)}",
  arguments: [{objectId: <the start function>}, {value: <boot>}], returnByValue: true}
```

`dist/shim-l3.meta.json` records size, sha256 and the start function. The build
(`scripts/build.mjs`) checks that the bundle carries no placeholder, evaluates to a two-argument
function, and is inert without a port.

- **boot**: strictly `{clstamp: "<digits>", bundler: "webpack"|"vite", pack}`; `pack` is a list
  of `bathysphere.l3-anchors/1` packs (anchors/README.md; one pack alone is accepted too), as
  hostd selects them: every pack that applies to the running build, developer packs first, then
  shipped ones, each highest version first. Among valid packs that apply (bundler, CLSTAMP range)
  the highest `version` of exactly one `id` is used, the first one on a tie (so a developer pack
  replaces a shipped pack of the same id with a version at least as high).
- **answer** (by value): `{status, pack}`. `status` is `bathysphere shim-l3 0.1.0: started`, or
  `inert: no port` (nothing else happens then); `pack` is the index in `boot.pack` of the pack
  shim-l3 validated and took, or `null` (none applies, or it did not start). hostd's health names
  that pack, so a developer pack whose envelope passes but whose body shim-l3 refuses is never
  reported as the one running.
- **port**: the shim's handler hands it out once per injection (`l3port()`; every later call gets
  `null`, so shim-l3 installs at most once per injection), and only hostd holds the handler: no
  page event is involved. The port sends only the §7.1 L3 ops; it closes when the shim stops, and
  shim-l3 then tears everything down (restores what it wrapped, unmounts, revokes blob URLs).

Ops used (§7.1, shapes as §8.2): `l3.health`, `surface.open {plugin, surface:
"gamePageSection"|"quickAccessTab", id, ctx}` -> `{inst, tree}`, `surface.close`, `ui.event`,
`ui.setting`, `link.open`, `dialog.answer`, `menu.run {plugin, id, ctx: {appid}}`,
`media.get {plugin, url}` -> `{mime, data}`, `plugin.instructions`, `copy.done {plugin}` -> `{}`
(sent before the text of a host Copy button is written, so hostd refuses plugins'
`clipboard.write` for the next 60 s). Pushes handled: `l3.mounts`,
`surface.tree` (surfaces and modals), `modal.open`, `modal.closed`, `dialog.open`, `dialog.closed`,
`route.open`, `route.close` and `sideMenus.close`.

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
  the centre of the slot's visible part (its box clipped by the window and by the ancestors that
  clip it, such as the page's scroll container; tested once part of it is on screen) hits the slot
  and the centres of the elements before it (Play) do not hit the slot.

### Quick Access tab (`quickAccessTab`)

One wrapper on the Quick Access renderer's memo `type` (`qam.browserView`/`qam.embedded`;
on Vite they are not exported, so the type is found on the live page with the same matcher). The
wrapper calls the previous `type` (chain-safe: another mod's wrapper stays in the chain). Its output
holds the menu body (`qam.tabsHost` matcher), drawn through a portal into the menu's own view, which
builds the tab list itself; the body's element gets a stand-in (the same function every render)
that, while any plugin has a Quick Access mount, adds one tab to that list, key `bathysphere-l3`, titled "Bathysphere" with an icon the host draws. Its panel lists
the plugins with a Quick Access mount (icon and name; a plugin with several tabs shows each as
`<name>: <title>`). A on one shows its panel there, under its name, in the renderer's own root as
on the other points, and moves focus into it; B that the plugin's tree leaves unused goes back to
the list, with focus on that plugin. The chosen plugin's surface is open while the Bathysphere tab
is selected and the menu visible, and closes otherwise (and on B); it opens again when the tab is
shown again. On teardown the previous `type` is restored. When another loader's wrapper replaced
the renderer's `type` first (its markers gone), the renderer is found from the menu's tab panels
(`qam.tabPanel`): up past the body's own fiber (its props hold `onFocusNavDeactivated`, whatever
function another loader gives it; below it are Steam's per-tab memos and the modal manager's root
memo), the nearest memo. Its `type` is wrapped whatever it is, and the body's element, which may
carry that loader's stand-in, is the one with the body's props. The wrapper acts only while it is
the memo's `type` (outermost). The renderer is looked for for 3 minutes after injection (every
250 ms for 10 s, then every 2 s); then, every 2 s for the injection, the point reads each wrapped
memo's `type` and, when it is no longer our newest wrapper, wraps it again on top (never over one of
ours) and moves the menu's fibers to it; more than 10 times in a minute pauses the point. Health is
ok once the menu, through our outermost wrapper, has drawn the list with our tab, with a detail when
the renderer was found from its tab panels or wrapped again. Self-test: when the menu renders 3 times
in a row, with our tab to add, and the tabs host is not in its output, the point pauses ("the Quick
Access tabs host (qam.tabsHost) was not found in the menu's render") so its panels fall back to L1
instead of the point staying healthy while drawing nothing.

### Route pages (`route`)

`route.open {plugin, id}` (hostd sends it for `ui.navigate`, SPEC §5.6) pushes
`/bathysphere/<plugin>/<id>` on react-router's history, which is found in the contexts above
Steam's top-level route switch (`route.switch`, live: the component that draws the first matching
route's page in its `TopLevelTransitionSwitch` container): Steam navigates as it does to its own
pages, and the switch draws nothing for a path it does not know. From timers and the history
listener, never inside Steam's render, the point puts a host element in that container, with its
own React root (`core.reactDomClient`) and every context above the container re-provided, so its
Focusables join Steam's focus tree there; no router or render patching, no portal. The host draws a
bar with the plugin's icon, its name and "Bathysphere plugin" outside the renderer, and the
plugin's `route` surface fills the rest, clipped below it. Focus moves into the page when it opens;
B, when the renderer does not use it, is left to Steam, whose root goes back, and the page closes
with its location; `route.close {plugin, id}` (the plugin's `Navigation.NavigateBack`) goes back
the same way while Steam shows that page. Steam's side menus close when a page opens and on
`sideMenus.close` (the plugin's `Navigation.CloseSideMenus`), through
`SteamUIStore.CloseSideMenus` (`route.sideMenus`, live: the class `window.SteamUIStore` is an
instance of). Self-tests: at start, `window.SteamUIStore` has `route.sideMenus`'s shape; one switch
with a container and a router history when a page opens; within 3 s of a page's path, the nav-node
capture and elementFromPoint at the bar's centre hitting the bar. A failure goes back from the open
page and pauses the point (a paused point ignores `route.open` and `sideMenus.close`); hostd then
opens routes in Home.

### Library context menu (`contextMenu`)

The library app context menu class (`contextMenu.libraryApp`, live) draws its `additionalActions` prop; a
`props` accessor on its prototype adds `contextMenu.menuItem` entries there whenever the menu gets props, so every
draw has them. Selecting one sends `menu.run` with the app's appid. The class comes from
`contextMenu.libraryAppOpener`, the exported component that draws it, run once at start; without that lookup it is
met when a game's menu first opens, and that one menu lacks the entries. Stopped, the accessor passes props through.

### Element trees (`elements`)

`src/elements.ts` holds the point (lookups, class tokens, plugin CSS, self-test, health) and
`src/render/elements.ts` draws the trees through React (`elementKit`). Its lookups are
`component.<name>` for Steam's components and `classes.<map>` (a `classMap` lookup without `key`,
the whole map) for the class tokens; one that does not resolve draws as a `div`, or leaves its
tokens as written, and health names it with `ok: true`. The shipped packs hold the point since
rule 15's paint budget and the frame backstop exist. Every mount is a host element with
`contain: layout paint` and `isolation: isolate` (inline, `!important`) around a `data-bs-plugin`
element; the plugin's CSS (wrapped by hostd in `@scope ([data-bs-plugin="<id>"])`) is the
`styles` push as one host `style` per document and plugin and a tree's `style` elements where they
are, class tokens mapped, written again on media only when it names a reference that arrived (at
most once every 100 ms, less often when a write is slow). Events carry their tree's `rev`, one `ui.event` per DOM event (the innermost
handler's; Steam's listeners still get it); refs report boxes with `ui.layout` (a component's first
host node, at most 10 reports a second); modals open through Steam's modal manager with the host
bar first and each part the plugin draws capped in a box of its own (Steam's dialog never scrolls
the bar away), never with the plugin's class names on Steam's containers, and B, a tap outside,
Cancel and an error in them close them through hostd; a host dialog over one is drawn in it, on
top, keeping Steam's focus, while the plugin's events wait (a Quick Access dialog brings the
renderer's styles into the main window's modal); a slot has an error boundary of its own. Host scans of Steam's page (theme colours, the game page's anchor)
skip a mount's elements. Self-test at start in a hidden test mount (scoped rule, fixed child kept
inside, Popover API, `inert`).

The host layer (SPEC §6.8 rules 10 and 12): a `ref` push of `showPopover` or `requestFullscreen` (hostd
spent the user activation) puts a host element in the node's window, and the kit draws the node's subtree
into it through a portal (the subtree is drawn anew there, and again in place when the layer closes): under
the host bar, in a mount of its own that fills the rest of the layer, on an opaque host background. The
element shows nothing until its view is drawn and shown in the window's top layer; the view going (its node
or slot no longer drawn, an error, the look turned off) closes the layer, and only a new call shows it
again. One layer per plugin, one view per layer, and none opens while a host dialog or an element-tree modal
is open in that document. The rest of the window is `inert` (counted per document, so two layers never
undo each other's) and Steam's focus goes to the layer's first stop, then back where it was when it closes.
`layout` reports the node's key as `layer` while it is open. B and Escape are caught on the layer's element
before anything in it, as are up and down; left and right go to the focused Focusable's own
`onGamepadDirection` and move between the layer's stops, never out of it. It closes on `hidePopover`,
`exitFullscreen` or its node leaving the tree, and the host closes it, running the plugin's `onCancelButton`
of the focused Focusable or the nearest one around it, on B, a host dialog of the plugin (before it opens),
a modal opening through shim-l3, the surface pausing, Steam's focus going outside it, a new element at the
top of its document (a modal of Steam's) and its window losing focus (Steam's Quick Access and Steam menus
are windows of their own).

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
GamepadButton/vgp contract, degraded notes), `gamePage`, `quickAccessTab`, `contextMenu`, `media`,
`route`, `elements` (only with a pack that holds it).
A report is sent when it changes; a failure is final for the injection.

## Deviations from SPEC v1.1 and needed changes elsewhere

- **Vite module scope.** Page code cannot read a chunk's module scope and SPEC v1.1 has no op to
  ask hostd for it, so the Vite pack gives values that live only there `reach: live`
  (`qam.browserView`, `qam.embedded`; see `anchors/README.md`). A `reach: module` component that
  is matched on the live page anyway is a degraded note (`via: live-fallback`).
- **Settings and secrets.** No op gives shim-l3 a setting's descriptor or value, so `setting`
  nodes are host lines "Change this in Bathysphere Home"; `textField {secret}` is the host line
  "Enter this in Bathysphere Home" (one readable stop each, so no focusable content disappears).
- **No clipboard op** for the shim: `code` nodes have no Copy button here.

## Tests

`npm test -w @bathysphere/shim-l3` builds, typechecks, bundles the tests and runs them.

- Unit (`node:test`, `test/*.test.ts`): pack validation (shipped packs; 5400 mutants, newline and
  non-ASCII leaves included, with the same verdict as compat-ci's validator, run through python3
  when present; a sample is kept with this validator's verdicts as compat-ci's
  `tests/fixtures/l3/pack-mutants.json`, which compat-ci replays and this test keeps current:
  `BATHYS_WRITE_PACK_MUTANTS=1` rewrites it), CSS-module class hashes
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
  the Bathysphere Quick Access tab (one tab, its list, A into a plugin's panel, B back to the list,
  open/close with the tab and the menu, teardown), context menu, re-injection, boot and build
  mismatches.
  `test/browser/route.test.ts`: a route page opened by `route.open` (router history, the switch's
  container, the host bar, focus, A, B back), Steam's side menus closing when it opens and on
  `sideMenus.close`, `route.close`, and its failing self-tests (a covered bar, a `SteamUIStore`
  without `route.sideMenus`'s shape).
  `test/browser/isolation.test.ts`: a lookup that fails (the Quick Access tabs host, the menu item
  class, the game page's overview) pauses only its point while the others report healthy and work;
  the slot never covers Play at 1280x800, 1920x1200 and 2560x1600 (a window taller than the page's
  scroll container) with a tall tree, scrolled or not, and its own hit test passes at every scroll
  position; a held D-pad at 50 ms through the slot both ways with tree pushes landing mid-sequence
  (no trap, focus kept by key) and no ghost ring after leaving from any kind of stop.
  `test/browser/elements.test.ts`: element trees (the shipped packs hold the point; health
  naming unresolved lookups; mounts, CSS scoping and tokens, fixed elements, slots, rich text,
  unsafe tags, props and URLs; presses with `rev`, typing, refs, `ui.layout` and its 2,000-box
  limit, the `ref` push; modals with B, a tap outside and Cancel; a host dialog over a tree; a
  failed self-test; a slot in another window; the host layer: its bar, mount and `inert`, `layout`'s
  `layer`, left and right to the focused Focusable and up and down kept, and its closing by B with the
  plugin's `onCancelButton`, `exitFullscreen`, the window's blur, a new top-level element and its node
  leaving). `BATHYS_EGV_TREES` set to a folder of EnhancedGV's
  checked trees (hostd's measurement) also draws its game-page section, panel and a modal.
  `test/browser/elements-guards.test.ts`: an error in a modal or a slot, the modal bar first, host
  scans skipping mounts, refs while a host dialog is open or after a stale key, `ui.layout` and
  media refreshes bounded, a component's box, one `ui.event` per DOM event, the host-written
  Button, an uncontrolled TextField, boxes not sent again, a view switching targets, modals' tree
  updates, ref pushes and media, and the ref operations; a host dialog in a modal on
  top (opened over it, or before it), the bar in view however tall the modal, a `ModalRoot`'s props,
  a portal skipped for a box, a component's node kept as its mark changes, nested enters, a disabled
  `Button`, no move after a host focus or a plugin's commit, and style writes every 100 ms at most, and both they and box measurements ten times their cost apart;
  a box reported again once a component is marked again, no `doc` on a `textarea`, a
  commit ending the user move for the plugin's trees in the document but not another plugin's, a
  Quick Access dialog styled in a main-window modal (the renderer's sheet installed once), and a
  `ModalRoot`'s content cap.
  Screenshots go to `.test-out/` at deviceScaleFactor 1.

`npm run lint` runs compat-ci's shim lint over this package (report-only).

## Licence

GPL-2.0-or-later (LICENSE). Parts are adapted from EnhancedGV (BSD-3-Clause); NOTICE lists them and
the bundled MIT code.
