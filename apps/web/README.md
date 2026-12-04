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
npm run fake-hostd -w apps/web -- [--lan] [--port N] [--no-catalog]
```

## What hostd serves

`/` and `/app/*` are served without a token (the page and its code hold no data); everything else
needs one (§8.1).

| path | file | notes |
|---|---|---|
| `GET /` | `dist/index.html` | no inline script or style; works under the §8.1 CSP as is |
| `/app/main.js` | the whole app, one ES module (renderer bundled in, minified, ~230 KiB) | no `eval`, no HTML sinks |
| `/app/app.css` | host screens' stylesheet | the renderer adopts its own as a constructed stylesheet |
| `/app/icon.svg`, `/app/NOTICE.txt` | favicon; licences of the bundled code | NOTICE.txt carries EnhancedGV's BSD-3-Clause notice |

Images come only from `/plugin-assets/<id>/<path>` (`asset:` references, and `plugins.list` `icon`)
and `/media/<id>?u=…` (`https://` URLs and `data-sha256:` references), never straight from a
plugin's URL. Both need the token, so the page fetches them itself (`src/api/assets.ts`:
`Authorization: Bearer`, `credentials: "omit"`, same-origin, no redirects, image types only) and
draws `blob:` URLs (the CSP's `img-src 'self' blob:`). Plugin surfaces get the fetcher as the
renderer's `mediaFetch` hook, and the renderer revokes its `blob:` URLs when it is destroyed; the
host's own screens (plugin icons in lists, headers and toasts) keep a bounded cache that revokes the
least recently used URL, and all of them when a phone forgets its pairing. Video plays directly only
from `@steam-media` hosts (the CSP's `media-src`).

## No framework

Plugin surfaces are the renderer's: it owns their DOM and the focus engine. What is left is a
handful of host screens made of lists and forms. A ~100-line DOM builder (`src/ui/dom.ts`: elements
and text nodes only, no HTML parsing, no inline styles) covers them with no runtime dependency, no
virtual DOM and nothing that the page's CSP (`script-src 'self'; style-src 'self'`) would block.
Screens re-render only the part whose data changed, so typing is never interrupted by a push.

## Connection and token (§8.1, D-WEB-AUTH)

There are no cookies: a browser sends a 127.0.0.1 cookie to every port, other uids' services
included, so hostd sets none and a `Cookie` header is never a credential. Every request that needs
one carries the token itself.

- The first statement of the bundle (`src/boot.ts`) moves `?token=` into sessionStorage and strips
  it from the address bar with `history.replaceState`, before any request that could carry it. The
  token never goes into localStorage, a WebSocket URL or any later request URL.
- The WebSocket at `/api/ws` offers the token as the subprotocol `bathysphere.token.<token>` next to
  `bathysphere.v1` (browsers cannot set headers on an upgrade); hostd selects `bathysphere.v1`, so the
  token is never echoed. Both names are bathys-proto's (`WS_PROTOCOL`,
  `WS_TOKEN_PROTOCOL_PREFIX`); `src/api/protocol.ts` holds them and a unit test compares them with
  `schemas/gen/proto-tables.json` `webSocket`.
- `src/api/client.ts`: `hello {client: "web"}`, requests matched by id, pushes, timeouts. A socket
  that drops is retried with backoff (0.5, 1, 2, 4, 8, then every 15 s, ±20%), at once when the
  page becomes visible or the network returns, and after every reconnect the screens reload and an
  open surface is opened again (a new `inst`; its modals and dialogs are gone with the old
  connection). A socket refused before it opens makes the client check the token with `GET /` and
  `Authorization: Bearer <token>`: a 403 there means hostd no longer accepts the token (it draws a
  new one at every start), so the page stops and says to reopen the link from Home instead of
  retrying forever; anything else is retried. A loopback page opened without its link has no token
  and says so at once.
- The client refuses, without sending them, the ops §8.2 does not give this page (trusted-only ops
  such as `consent.answer`, and for a paired phone the "not for remote devices" ops). hostd enforces
  the same table; the screens hide the controls. `src/api/access.ts` is compared with
  `bathys_proto::api::op_access` by a unit test.
- What hostd sends is drawn as text, never parsed as HTML; image `src`s are this page's own `blob:`
  URLs only, links `#/` routes only, except each consent line's FAQ link (below), and an openUrl
  dialog opens only an `https:` URL, with `noopener,noreferrer`.
  `plugins.list` entries the page cannot draw (wrong types, unknown enum values, own `__proto__`
  keys) are dropped at the boundary (`src/model/wire.ts`) with a notice, plugin toasts are cut to the
  §5.3 limits (title 64, body 300 chars) and every toast is bounded, and a screen that still throws
  while it is built is replaced by a "could not be drawn" notice: the navigation keeps working.

## Consent stays on the handheld (§4, §8.2)

The store's Install and the updates' Update send `install.start {source: "catalog"}` and
`update.apply`. When hostd answers with a ConsentRequest the page shows **Confirm on your
handheld**: what the prompt in Home asks (read-only: who asks, then the request's `lines` in the
catalogue's words, §4.1, each with a "What does this mean?" link to its section of
`docs/consent-faq.md` on GitHub, in a new tab with `noopener noreferrer`, until the website is
live), a waiting state, and no Allow or Don't allow control. The build puts the catalogue's lines
in from `crates/bathys-proto/consent-lines.json`, and a line whose id it lacks is left out. The web UI never sends `consent.answer` or `consent.pending` (both trusted-only), ignores a
`consent.request` push (sent to trusted clients only), and learns the outcome from
`consent.resolved {consentId, accepted}`, which hostd sends to the connection that started the
request: accepted (installed or updated), or declined or withdrawn (expired, replaced, the plugin
uninstalled or revoked), which the card says before it is dismissed. The plugin list showing the new
version also settles it (after a reconnect the push went to the old connection). Tests check all of
this, and that hostd's rule refuses `consent.answer` from a web connection even when something on
the page sends it.

## Phones (§8.5)

On the LAN port (https only) a browser with no device token is unpaired: it sends no `hello`, only
`remote.pair.complete {code, deviceName}`. The token it gets is kept in localStorage only when
"Remember this phone" is ticked (it starts unticked; else sessionStorage), used the same way
(subprotocol on the upgrade, `Authorization: Bearer` for assets and media), and dropped when hostd
stops accepting it (revoked or expired), which sends the phone back to the pairing page. A paired
phone can open plugin pages, browse the store and check for updates; installing, enabling,
uninstalling, applying updates and changing settings are refused to it by §8.2 and hidden here.
Re-enabling a plugin's paused Steam functions is `plugin.enable` too: the page offers it and shows
the refusal.

## What the page shows from §8.2

- **Settings form**: generated from `plugins.list` `settings` (the installed manifest's
  definitions: labels, types, select options, slider min/max/step), in manifest order, with the
  values of `plugin.settings.get`; a value the user never changed shows the definition's `default`.
  A definition the page cannot draw is left out; hostd checks every value and its refusal is shown
  next to the field. The same definitions are the renderer's fallback for a bare `setting` node.
- **Plugin icons**: `plugins.list` `icon` (a `/plugin-assets/` path of the plugin's own). Catalog
  entries show a generic icon until the plugin is installed: v1.1 serves no catalog icons.
- **Game-page sections**: without an app id in the route a section opens for `health.focusAppid`
  (the game page Steam shows on the handheld, else the running game) and follows it on
  `health.changed`; an app id can still be typed, and the focused game is offered next to recent
  ones.
- **Copy** (D-COPY-PATH): a `code` node's Copy and the Run-this-yourself card's Copy buttons write
  the clipboard of the browser in the user's hand, then send `copy.done {plugin}`, which starts
  hostd's 60 s `clipboard.write` lockout.
- **Toasts** show for the push's `durationMs` (clamped to 1,000–10,000 ms; 4,000 without one).
- **Health** lists `hardware.warnings`, the image worker (`media`) and the game in focus.
- **Steam functions paused** (`shimCallsSuspended`): a notice on the plugin page with "Re-enable
  Steam functions", which sends `plugin.enable` for the plugin; a refusal (a paired phone) is shown.
- **DASH** cannot play under the CSP the fake hostd sends (`connect-src 'self'`, no `blob:` in
  `media-src`); a `dash`-only video shows its poster (see the renderer's README).

## Tests

- `test/unit` (node:test): the client against a fake socket and clock (ids, errors, timeouts,
  pushes, local refusals, backoff, the token subprotocol, the token check after a refused upgrade,
  unauthorized, pairing); token capture; authenticated media fetches and the `blob:` URL cache;
  routes; media references; the settings form; toast durations; the access table, push names,
  setting keys, WebSocket names and permission wording compared with bathys-proto's sources,
  proto-tables.json and SPEC.md; static rules (SPDX, no HTML sinks or inline styles, the built page
  under the CSP).
- `test/browser` (Playwright, Chromium) against `test/fake-hostd`, a fake hostd with §8.1's HTTP
  rules (no cookies; the token subprotocol, `Authorization: Bearer` or `?token=` on `/`; `/` and
  `/app/*` without a token; a `Cookie` header from the page counts as a violation) and the §8.2 ops
  the UI uses (bathys-proto shapes; requests and pushes validated against
  `schemas/hostd-api.schema.json`; access as `check_access`; connection-bound ops per connection),
  over plain HTTP and, for phones, HTTPS with a throwaway self-signed certificate. Its WebSocket
  server (`ws.ts`) is a small RFC 6455 implementation so tests can refuse upgrades and drop sockets.
- `scripts/proto-check.mjs` compiles `test/proto-check/main.rs` with rustc against the workspace's
  compiled bathys-proto and runs every request, result, push and delivered tree the browser tests
  exchanged through `normalize_params`, `normalize_result`, `check_push` and `validate_delivered`,
  after a negative control. It honours `CARGO_TARGET_DIR`.
- `test/browser/hostile.test.ts`: a hostile hostd (results with script-like strings,
  `javascript:` and protocol-relative URLs, wrong types, own `__proto__` keys; pushes that break the
  schema, are not JSON, are 2 MiB, or carry a `javascript:` openUrl or a consent request) on every
  screen; the https openUrl tab has no opener, no referrer and no token; a page on another origin
  cannot read the token from the web UI's tab. These fakes write no transcript (their messages are
  invalid on purpose).
- Screenshots (deviceScaleFactor 1) of every screen at 390×844 and 1280×800 are in
  `test/screenshots/`.
