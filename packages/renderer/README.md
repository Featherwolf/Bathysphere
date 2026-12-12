# @bathysphere/renderer

The web renderer for Bathysphere's delivered UI trees (SPEC §6) with a gamepad and keyboard focus
engine (§6.6). The web UI (`apps/web`) draws every plugin surface, modal and host dialog with it.
MIT. No runtime dependencies: `dist/index.js` is one ES module (the SDK's tree validator is bundled in).

```ts
import { createRenderer } from "@bathysphere/renderer";

const r = createRenderer(document.getElementById("app")!, {
  pluginName: "Performance",
  onEvent: (e) => send(e),            // see "Events" below
  onClose: () => showPluginList(),    // B with nothing left to close
  media: (ref, kind) => `/media/${pluginId}?u=${encodeURIComponent(ref)}`, // asset:, data-sha256:, https:
  canPlayVideo: (url) => steamMediaOrigins.has(new URL(url).origin),       // @steam-media only
  linksEnabled: granted.includes("ui.openUrl"),
  mediaFetch: (url) => fetchWithToken(url),     // Promise<Blob | null>: media drawn from blob: URLs (§8.1, no cookie)
  settings: (key) => settingDescriptor(key),   // bare `setting` nodes only (hostd expands them)
  instructions: (id) => instructionData(id),   // for `instructions` nodes
  theme: "auto",                               // "dark" | "light" | "auto" | { mode, tokens, scale }
  input: { keyboard: true, gamepad: true, pointer: true },
  domFocus: true,                              // false: the host keeps DOM focus (shim-l3 in Steam's Focusable)
});
r.render(openResult.tree);   // surface.open: a new instance (UI state reset, focus on the first stop)
r.update(push.tree);         // surface.tree: same instance (state kept, focus restored by key or path)
r.openModal(m.modalId, m.tree, m.pluginName); r.updateModal(id, tree); r.closeModal(id);
r.openDialog(dialogOpenPush); r.closeDialog(dialogId);
r.toast(title, body, durationMs);   // a toast push; durationMs 1,000–10,000 (default 4,000)
r.setVisible(false);         // surface hidden: playing video pauses
r.destroy();
```

## Events

`onEvent` receives what the host must forward to hostd (§8.2). `modalId` is set for events from a
modal tree (send them with `surface: "modal", id: modalId`).

| event | send |
|---|---|
| `{kind: "ui.event", handler, value?}` | `ui.event {plugin, surface, id, inst, handler, value?}` |
| `{kind: "ui.setting", key, value}` | `ui.setting` (a host-drawn `setting` control changed) |
| `{kind: "link.open", href}` | `link.open` (only emitted when `linksEnabled`) |
| `{kind: "copy", text}` | write `text` to the clipboard, then send `copy.done {plugin}` (the renderer shows the §6.2 toast) |
| `{kind: "dialog.answer", dialogId, value}` | `dialog.answer`; for an `openUrl` dialog `true` also means "open `url` in a new tab with `noopener,noreferrer`" (the renderer never opens URLs) |
| `{kind: "modal.close", modalId}` | `surface.close {surface: "modal", id: modalId}` |
| `{kind: "section.toggle", key, open}` | informational (the plugin's `onToggle` arrives as `ui.event`) |

## What it draws

Every node of §6.1, Phase A and B, from the delivered form (`date`/`number` already formatted,
`data-sha256:` image references, richText as the sanitised `doc`):

- Layout: panel, section (collapsible header is a stop; closed sections draw no children; open state
  kept per key, `defaultOpen` only the first time), row (`wrap`), column, list, tabs, card (one stop
  when interactive, `clampLines`), divider, spacer.
- Content: text (variants, tone, icon, `focusStop` readable stop), image (resolver only, lazy within
  one viewport, `size`/`aspect`/`fit`, `zoomable` fullscreen viewer, placeholder with the alt text on
  failure), progress (busy), badge, tags, field, skeleton, callout, code (Copy button, the §3.2
  administrator and "Downloads or runs code" banners, computed with a port of hostd's shell checks).
- Controls: button, toggle, slider (left/right by `step`, 400/50 ms repeat, notches), select (host
  popup), textField (A edits, `secret` masked, echo-safe controlled value), chips (one stop per chip,
  shown at once), instructions (the Run-this-yourself card), setting (the control hostd delivered:
  label, `control`, current value, slider range, select options; a change is `ui.setting`; its stop
  id is `s:<setting key>`; the same setting with the same control in a new tree is updated in place,
  so a slider drag or a text edit goes on while hostd delivers the tree again, and a text setting
  being edited keeps what was typed until editing ends; a bare `{type, key}` from an older hostd uses
  the `settings` option, else a "Not available here" line).
- Media: video (ladder: `sources` in order, then `dash` through a small MSE player adapted from
  EnhancedGV, then the poster; 12 s no-frame skip, 40 s give-up, one retry on an explicit selection;
  muted autoplay only while ≥ 50% visible and the surface is shown; one playing video per surface;
  X unmutes; fullscreen is an in-renderer layer, never `requestFullscreen`), mediaGallery (hero owns
  left/right, thumbnail strip is a focus row, A play/pause or fullscreen, X mute, Y fullscreen, stills
  dwell, videos advance on `ended`, nothing advances in fullscreen), richText (DOM and text nodes only,
  readable stops of at most `chunk` chars split at block boundaries and spaces, `clamp` + Show more,
  links are never `<a href>`: A sends `link.open`, several links open a host list; clips muted, looping,
  visible-only, poster otherwise).
- Fallbacks (§6.5): a video that cannot play is its poster; a gallery degrades to stills; a node the
  renderer cannot draw is the host line "Not available here", still a readable stop if it was focusable.
- Host layers, closed by B in this order: fullscreen viewer, select popup, host dialog, modal, then
  the surface (`onClose`). Host dialogs: details (Y), confirm (destructive → focus on Cancel),
  openUrl (domain in bold; the confirm ignores input for 1 s), link list, Run this yourself.

### The gate

`render`/`update`/`openModal` check the tree first (`checkDeliveredTree`, exported). An invalid tree
never reaches the views: the renderer draws the §6.3 error card (plugin name, error, JSON pointer).
The prop rules are `@bathysphere/sdk`'s `validateWireTree`, applied per node to its plugin-tree
equivalent; the delivered-only rules and the cross-node rules are the gate's own. A differential run
against `bathys_proto::ui::validate_delivered` (`scripts/diff-delivered.mjs`, 4 × 20,000 seeded
mutants of the delivered fixtures) agrees on every verdict, error code and pointer.

## Focus and input (§6.6)

| input | keyboard | gamepad (standard mapping) |
|---|---|---|
| move (spatial) | arrows | D-pad, left stick |
| A / B | Enter / Escape | 0 / 1 |
| X / Y | X / Y | 2 / 3 |
| LB / RB (tabs) | Q / E | 4 / 5 |

Directions repeat after 400 ms, then every 50 ms, on the renderer's own timer (key auto-repeat is
ignored). Letter keys are text while a text field is being edited. Spatial rules: horizontal moves stay
in the visual line; vertical moves take the nearest line and keep the column being travelled
(MAINTAIN_X); only stops of the topmost layer take focus; a focused stop is centred with an instant
`scrollIntoView` (EnhancedGV). Focus is restored by key (or path) after `update`: the same stop, else
the next one in reading order, else the previous one. The footer legend shows A (actionLabel or the
host default), X and Y labels, Y "Details", LB/RB and B for the focused stop; readable stops have no A.

A button still held when a layer opens or closes (a select popup, a dialog, fullscreen) acts again
only after it is released: the gamepad B that closes a popup does not also close the surface, and the
A that opens a select does not pick an option. With `domFocus: false` the renderer never sets
`tabindex` on its stops or calls `focus()`: focus is its own state and the `bs-focused` class, for a
host whose own element keeps DOM focus (shim-l3 draws inside Steam's Focusable; moving DOM focus to a
stop there lost Steam's focus on every re-render).

## Theming and sizes

Semantic tokens on `.bs-root` (`--bs-bg`, `--bs-surface`, `--bs-text`, `--bs-text-muted`,
`--bs-accent`, `--bs-focus`, `--bs-good`, `--bs-warn`, `--bs-bad`, … and sizes `--bs-fs-*`,
`--bs-gap-0..4`, `--bs-radius`, `--bs-stop-min`), dark (default), light and auto
(`prefers-color-scheme`). Sizes are in logical pixels, `--bs-lpx` = 1 CSS px at 1280 px of container
width and 1.5 CSS px at 1920 px (body text 20 px on a Steam Deck at 1280×800, 30 px on a 1920×1200
OXP3; focus stops at least 52 logical px tall). `theme.scale` multiplies it. `theme.tokens` accepts
`--bs-*` names only, with plain values: colours, lengths, quoted font names and the colour and math
functions (`rgb()`, `oklch()`, `color-mix()`, `calc()`, `var()`, …); a value with `url()` or any other
function that could load something, an escape, `;`, braces, `@`, `<`, `>` or `!` is ignored.

The stylesheet needs no inline styles. By default it is installed as a constructed stylesheet
(works under the web UI's `style-src 'self'`); pass `styles: "none"` and link
`@bathysphere/renderer/renderer.css` instead if preferred. `adoptStyles(doc)` installs it in another
document, once per document (a host that moves a renderer's element there). Dynamic values use CSSOM
`setProperty`.

## Headless test API

`@bathysphere/renderer/headless` runs the same views, focus engine and dialogs on a small in-memory
DOM in Node (no layout: rows lay out side by side, everything else stacks; no media playback, so
every video is its poster):

```ts
import { createHeadlessRenderer } from "@bathysphere/renderer/headless";
const r = createHeadlessRenderer({ pluginName: "Notes" });
r.render(tree);
r.test.press("down"); r.test.press("a");
r.events;           // [{ kind: "ui.event", handler: "h:3" }]
r.test.focused();   // { id: "k:save", type: "button", role: "button", label: "Save", readable: false }
r.test.legend(); r.test.layers(); r.test.stops(); r.test.hold("right"); r.test.release("right");
```

The same `test` object exists on the browser renderer (`renderer.test`).

## Tests

`npm test -w packages/renderer` builds, typechecks and runs:

- `test/*.test.ts` (node:test, headless): every shared fixture of `schemas/fixtures/ui-trees` (valid
  and SDK-generated, delivered by `test/deliver.ts`) renders without the error card and with a stop
  for every focusable node; every invalid fixture is stopped by the gate with the host's code and
  pointer and never reaches the views; the SDK diff corpus (1,008 trees); richText doc fixtures;
  instruction-command fixtures; per-node behaviour; dialogs and modals; restore; repeat; static
  checks (no HTML sinks, no inline styles, no `requestFullscreen`, SPDX, NOTICE).
- `test/browser/*.test.ts` (Playwright, Chromium, the web UI's CSP of §8.1): navigation order with
  real layout, centring, restore after re-render, the 400/50 ms repeat from keyboard and Gamepad API,
  gallery left/right ownership and fullscreen, text fields, popups, pointer; video autoplay at the 50%
  threshold, one playing video, the ladder, DASH through MSE and the §6.4 manifest rules; screenshots.
- `test/browser/hostile.test.ts`: every string of every delivered fixture and of hostile richText docs
  replaced by script-like strings, `javascript:` URLs, CSS-injection strings, prototype keys and 4 KiB
  strings, under the web UI's CSP and with no CSP at all (shim-l3 has none in Steam); A, X and Y on
  every stop; hostile dialogs, modals, toasts, settings, instructions and theme tokens. Nothing
  executes, no dangerous element or attribute appears, every image comes from the media resolver, no
  request leaves the origin; refused trees and docs draw only the error card; a 2 MiB tree and a
  512 KiB one-word doc render in bounded time. (Planting an `insertAdjacentHTML` in the bundle makes it
  fail at once.)
- `test/browser/gamepad.test.ts`: Gamepad API only, 1280x800 and 1920x1200, one tree with every node
  type: every stop reachable with the D-pad, on screen, ringed and legended; A then B on every stop
  never traps or closes the surface; a held D-pad steps through in order; screenshots
  `gamepad-{1280x800,1920x1200}-{top,middle,bottom,thumb,popup,dialog,fullscreen}.png`.

`npm run fixtures:delivered` writes the shared delivered fixtures: `schemas/fixtures/ui-trees/delivered/`
(the shared valid fixtures in delivered form, with expanded settings, plus `settings--*` and
`limits--*` cases from `test/delivered-cases.ts`) and `schemas/fixtures/ui-trees/delivered-invalid/`
(each with the pointer and code in `expectations.json`). `bathys_proto::ui` tests and this package's
tests check both sets, and `scripts/diff-delivered.mjs <checker>` compares the gate with
`validate_delivered` on mutants of them. It also keeps a copy of `sdk-generated--phase-b.json` in
`test/fixtures/delivered/`, which apps/web's fake hostd reads.

Screenshots (deviceScaleFactor 1) in `test/screenshots/`: `sample-{dark,light}-{1280x800,1920x1200}.png`
(top of the sample panel, slider focused), `…-media.png` (gallery hero focused), `…-list.png` (list,
card, code) and `dialog-dark-1280x800.png`.

## Notes

- DASH in the web UI: with the CSP of §8.1 (`connect-src 'self'`, `media-src` without `blob:`) the
  MSE player can neither fetch the manifest nor attach its MediaSource, so a `dash` video ends at its
  poster there; progressive `sources` play. The tests run DASH with `connect-src <video origin>` and
  `media-src … blob:` to show what it would take.
- Code adapted from EnhancedGV (BSD-3-Clause) is listed in `NOTICE`.
