<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# Bathysphere web UI (`apps/web`)

The phone and desktop-browser UI that hostd serves (SPEC §2, §8): plugin list with robustness labels
and live status, plugin pages (panels, Quick Access tabs, game-page sections, commands, menu
entries, settings, Run-this-yourself cards), store, updates, host settings, health, phone pairing
(§8.5) and toasts. Plugin surfaces, modals and host dialogs are drawn by
[`@bathysphere/renderer`](../../packages/renderer). GPL-2.0-or-later, by Featherwolf.

```
npm run build -w apps/web     # → apps/web/dist, installed as $prefix/share/bathysphere/web/
npm test -w apps/web          # build, typecheck, unit, browser (Playwright), proto-check
npm run fake-hostd -w apps/web -- [--lan] [--port N] [--no-catalog] [--setting-defs]
```

## What hostd serves

| path | file | notes |
|---|---|---|
| `GET /` | `dist/index.html` | no inline script or style; works under the §8.1 CSP as is |
| `/app/main.js` | the whole app, one ES module (renderer bundled in, minified, ~230 KiB) | no `eval`, no HTML sinks |
| `/app/app.css` | host screens' stylesheet | the renderer adopts its own as a constructed stylesheet |
| `/app/icon.svg`, `/app/NOTICE.txt` | favicon; licences of the bundled code | NOTICE.txt carries EnhancedGV's BSD-3-Clause notice |

Images come only from `/plugin-assets/<id>/<path>` (`asset:` references) and `/media/<id>?u=…`
(`https://` URLs and `data-sha256:` references), never straight from a plugin's URL. Video plays
directly only from `@steam-media` hosts (the CSP's `media-src`).

## No framework

Plugin surfaces are the renderer's: it owns their DOM and the focus engine. What is left is a
handful of host screens made of lists and forms. A ~100-line DOM builder (`src/ui/dom.ts`: elements
and text nodes only, no HTML parsing, no inline styles) covers them with no runtime dependency, no
virtual DOM and nothing that the page's CSP (`script-src 'self'; style-src 'self'`) would block.
Screens re-render only the part whose data changed, so typing is never interrupted by a push.

## Connection and token (§8.1)

- The first statement of the bundle (`src/boot.ts`) moves `?token=` into sessionStorage and strips
  it from the address bar with `history.replaceState`. hostd answered that first load with the
  `bathys_s` cookie (HttpOnly, SameSite=Strict), which the WebSocket upgrade carries: browsers
  cannot set headers on a WebSocket, and the token never goes into a WebSocket URL, localStorage or
  any later request URL.
- `src/api/client.ts`: `hello {client: "web"}`, requests matched by id, pushes, timeouts. A socket
  that drops is retried with backoff (0.5, 1, 2, 4, 8, then every 15 s, ±20%), at once when the
  page becomes visible or the network returns, and after every reconnect the screens reload and an
  open surface is opened again (a new `inst`; its modals and dialogs are gone with the old
  connection). A socket refused before it opens makes the client ask for a new cookie with
  `GET /` and `Authorization: Bearer <stored token>`; a 403 there means hostd no longer accepts the
  token (it draws a new one at every start), so the page stops and says to reopen the link from
  Home instead of retrying forever.
- The client refuses, without sending them, the ops §8.2 does not give this page (trusted-only ops
  such as `consent.answer`, and for a paired phone the "not for remote devices" ops). hostd enforces
  the same table; the screens hide the controls. `src/api/access.ts` is compared with
  `bathys_proto::api::op_access` by a unit test.
- What hostd sends is drawn as text, never parsed as HTML; image `src`s are same-origin paths only,
  links `#/` routes only, an openUrl dialog opens only an `https:` URL, with `noopener,noreferrer`.
  `plugins.list` entries the page cannot draw (wrong types, unknown enum values, own `__proto__`
  keys) are dropped at the boundary (`src/model/wire.ts`) with a notice, plugin toasts are cut to the
  §5.3 limits (title 64, body 300 chars) and every toast is bounded, and a screen that still throws
  while it is built is replaced by a "could not be drawn" notice: the navigation keeps working.

## Consent stays on the handheld (§4, §8.2)

The store's Install and the updates' Update send `install.start {source: "catalog"}` and
`update.apply`. When hostd answers with a ConsentRequest the page shows **Confirm on your
handheld**: what the prompt in Home asks (read-only), a waiting state, and no Allow or Don't allow
control. The web UI never sends `consent.answer` or `consent.pending` (both trusted-only), ignores a
`consent.request` push (sent to trusted clients only), and learns the outcome from the plugin list
(`plugins.changed`). Tests check all of this, and that hostd's rule refuses `consent.answer` from a
web connection even when something on the page sends it.

## Phones (§8.5)

On the LAN port (https only) a browser with no device token is unpaired: it sends no `hello`, only
`remote.pair.complete {code, deviceName}`. The token it gets is kept in localStorage when "Remember
this phone" is ticked (else sessionStorage), turned into the session cookie the same way, and dropped
when hostd stops accepting it (revoked or expired), which sends the phone back to the pairing page.
A paired phone can open plugin pages, browse the store and check for updates; installing, enabling,
uninstalling, applying updates and changing settings are refused to it by §8.2 and hidden here.

## Decisions and gaps in the spec

- **Setting definitions**: §8.2 gives a web client the values (`plugin.settings.get`) but not the
  manifest's `settings` definitions (labels, ranges, options); Home reads the installed manifest
  from disk. The form is built from definitions when `plugins.list` entries carry `settings`
  (proposed; not in bathys-proto's `PluginEntry`) and otherwise from the values: booleans as
  switches, strings as text fields, numbers as number fields, labelled by key, with hostd checking
  each value. A `setting` node in a tree whose definition is unknown draws the renderer's "Not
  available here" line rather than a guessed control.
- **The running game**: no op tells a web client which game runs or lists the library, so a
  game-page section asks for the Steam app id (recent ones are offered).
- **Pairing page**: §8.1 requires the token on every TCP request, static ones included, but an
  unpaired phone has none; the pairing page can only load if hostd serves `/` and `/app/*` (and an
  unpaired `/api/ws`) on the LAN port without a token. The fake hostd does that.
- **Copy**: §6.2 says Copy goes "through hostd", but §8.2 has no op for it; the web UI copies into
  the clipboard of the browser in the user's hand.
- **Catalog icons**: `CatalogEntry.icon` is a TUF target path with no route in §8.1, so store cards
  show the name's initial.
- **DASH** cannot play under the §8.1 CSP (`connect-src 'self'`, no `blob:` in `media-src`); a
  `dash`-only video shows its poster (see the renderer's README).

## Tests

- `test/unit` (node:test): the client against a fake socket and clock (ids, errors, timeouts,
  pushes, local refusals, backoff, the cookie refresh, unauthorized, pairing); token capture;
  routes; media references; the settings form; the access table, push names, setting keys and
  permission wording compared with bathys-proto's sources and SPEC.md; static rules (SPDX, no HTML
  sinks or inline styles, the built page under the CSP).
- `test/browser` (Playwright, Chromium) against `test/fake-hostd`, a fake hostd with §8.1's HTTP
  rules and the §8.2 ops the UI uses (bathys-proto shapes; requests and pushes validated against
  `schemas/hostd-api.schema.json`; access as `check_access`; connection-bound ops per connection),
  over plain HTTP and, for phones, HTTPS with a throwaway self-signed certificate. Its WebSocket
  server (`ws.ts`) is a small RFC 6455 implementation so tests can refuse upgrades and drop sockets.
- `scripts/proto-check.mjs` compiles `test/proto-check/main.rs` with rustc against the workspace's
  compiled bathys-proto and runs every request, result, push and delivered tree the browser tests
  exchanged through `normalize_params`, `normalize_result`, `check_push` and `validate_delivered`,
  after a negative control.
- `test/browser/hostile.test.ts`: a hostile hostd (results with script-like strings,
  `javascript:` and protocol-relative URLs, wrong types, own `__proto__` keys; pushes that break the
  schema, are not JSON, are 2 MiB, or carry a `javascript:` openUrl or a consent request) on every
  screen; the https openUrl tab has no opener, no referrer and no token; a page on another origin
  cannot read the token from the web UI's tab. These fakes write no transcript (their messages are
  invalid on purpose).
- Screenshots (deviceScaleFactor 1) of every screen at 390×844 and 1280×800 are in
  `test/screenshots/`.
