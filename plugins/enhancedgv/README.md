# EnhancedGV for Bathysphere

*Enhanced Game View: the Steam store page on each game's page.*

This is the Bathysphere port of EnhancedGV 0.21.1, a Decky Loader plugin by Featherwolf. It shows
what a game's Steam **store page** shows (trailers, screenshots, description, features, reviews,
the Steam Deck rating and the update history) on the game's own page. It works for non-Steam
shortcuts too, emulated games included.

Licence: BSD-3-Clause (`LICENSE` is EnhancedGV's licence, unchanged). Plugin id
`io.github.featherwolf.enhancedgv`.

## What it does on Bathysphere

The plugin contributes three surfaces. Bathysphere draws them; the plugin only hands over trees of
nodes (SPEC §6), so nothing here touches Steam's pages.

| Surface | Where it appears | What it shows |
|---|---|---|
| Game-page section **Store** | Inside Steam's game page while the Steam-internals layer (L3) is healthy; otherwise on the game's page in Bathysphere Home | The store panel (below) |
| Quick Access tab **EnhancedGV** | Steam's Quick Access menu (L3), or Home and the overlay | This game, language, sections, non-Steam games, troubleshooting, patch notes |
| Panel **EnhancedGV** | A game's page in Bathysphere Home | "This game" with the match editor, then the store panel. With no game on screen it lists the recently played games to pick from |

The store panel, in the original's order:

- **Header row**: Steam's review summary, the Steam Deck badge, and "via Hasheous" or "via IGDB"
  for a game Steam doesn't sell.
- **What's this game about?**: the short description, as one readable focus stop.
- **Videos & screenshots**: a host-drawn gallery, trailers first (VP9 WebM, then H.264 MP4, plus the
  DASH manifest), then screenshots, at most 64 items. A listing without any shows its header art.
- **About this game**: the description as rich text (sanitised by Bathysphere), split into
  readable stops.
- **Features & details**: genre and category tags, developer, publisher, release date (or "Coming
  soon"), platforms, controller support, achievements, Metacritic (opens in the browser), price and
  discount, languages.
- **Steam Deck**: the rating and each check, marked pass, caution, fail or info, translated where
  the plugin knows the check.
- **Reviews**: all reviews, the last 30 days, Steam Deck players and the reviews in your language,
  with the positive share; filter chips All, Positive, Negative and Steam Deck (always newest
  first); review cards that open the full review.
- **Update history**: the developer's announcements and Valve's update notes, each opening the full
  post with **View online**. A non-Steam Switch game gets its newest three releases' changes from
  perfectly-nintendo.com, with a link to the full article.

Store details paint first; reviews, the update history and the Deck report fill in behind
skeletons. When Steam answers that it has nothing for the game (no Deck report, no reviews, no
news), the section shows its empty state ("No Steam Deck compatibility report.", "No reviews
available.", "No recent updates."), as the original did; a Deck report with empty results is the
"Deck: Unknown" rating. Only a request that failed says "Couldn't load this section", on its own,
and is tried again a minute later. Store text follows the Steam client's language (`l=`) and region
(`cc=`). The plugin's own strings are English or Portuguese (Brazil), automatic by default.

### Non-Steam games

A shortcut is matched to a store page by its title: an exact Steam title wins and is saved. Without
one, and with **Look up emulated games** on, the plugin works out the system from the shortcut's
launch command (the ROM's extension and folder, or the emulator) and asks, in this order: Hasheous'
IGDB proxy (only with a Hasheous application key you entered), your own IGDB account (if you added
one), and Hasheous' keyless ROM index (a title search, then a bounded walk over reference ROM
hashes: at most 24 lookups). Only the title and the system's name leave the device, never the
launch command or a file path. Failing all that, Steam's best guess is taken. Matches are saved and
redone when matching improves or the shortcut's system changes; a match you set yourself is never
redone. While **Look up emulated games** is off, a match to Hasheous or IGDB is kept but shown as
not matched, and no request goes to any of those hosts. When the lookup itself fails (no network,
Steam's search down), the panel says it couldn't check and why, and the game is looked up again a
minute later; "isn't matched to a store page yet" is kept for games nothing matched. A Steam game
whose saved match cannot be read at that moment still shows its own store page.

Without a Hasheous key or your own IGDB account, an emulated game gets Hasheous' description and
logo only: cover art and screenshots come from IGDB, through Hasheous' proxy with a key or with your
account.

**This game** in Quick Access and on the Home page shows the shortcut, its system and its store
page. You can type a Steam app ID or store link, `igdb:<id>`, `hasheous:<id>` or an igdb.com link,
press **Detect again**, or **Leave unmatched** (the store panel is then empty for that game).

### Settings

| Setting | Values | Default |
|---|---|---|
| Videos & screenshots | Hidden / Shown | Shown |
| About this game | Hidden / Collapsed / Expanded | Expanded |
| Features & details, Steam Deck compatibility, Reviews, Update history | Hidden / Collapsed / Expanded | Collapsed |
| Language | Automatic / English / Português (Brasil) | Automatic |
| Look up emulated games | on / off | off |

Quick Access also has your IGDB account (Client ID and a masked Client Secret; Save needs both;
Remove erases the ID, the secret, the access token and the IGDB data fetched with them), a Hasheous
application key, **Test artwork lookup** (each step with ✓ or ✗ and why, naming the half of an IGDB
account that is missing), **Clear cached store data**, the plugin's status and last error,
diagnostics, and **Patch notes for this version**. Bathysphere keeps the keys in its encrypted secret
store. The saved Client ID stays in its field, as in the original (it is not secret: it goes in
every IGDB request header), so a new secret can be entered without typing the ID again; the secret,
the access token and the Hasheous key are never drawn again.

**Set these in Bathysphere Home, not in Steam's Quick Access.** Inside Steam (L3) Bathysphere draws
**Look up emulated games** as "Change this in Bathysphere Home" (it is a `when` toggle, which
decides the hosts the plugin may reach: SPEC §3.2, §6.2), and draws "Enter this in Bathysphere
Home" in place of the IGDB Client Secret and the Hasheous key fields. The Client ID field is still
drawn there, but **Save credentials** cannot be enabled without the secret. The original switched
the toggle and took the keys in Steam's Quick Access. The plugin cannot tell which of the two
places draws its tab, so it cannot point there itself.

## Permissions

| Permission | Why |
|---|---|
| `network` | Store data, reviews, news, the Deck report and, when turned on, the non-Steam sources (hosts below) |
| `storage` | Saved matches per game (`match:<appid>`) and the cache generation |
| `secrets` | Your IGDB Client ID and Secret, the IGDB access token, and a Hasheous key, if you enter them |
| `files.plugin` | The disk cache (`cache/`) and the perfectly-nintendo.com pages that `net.fetch` saves to `tmp/`, which can be larger than a reply may carry inline |
| `notifications` | The "Cleared N cached file(s)" toast |
| `steam.apps.read` | The game's name, whether it is a shortcut, and the recently played games for the Home page picker |
| `steam.shortcuts.read` | A shortcut's launch command, to tell which system an emulated game is for. It is read in the sandbox; only the system's name is ever sent anywhere |
| `ui.openUrl` | Metacritic, **View online** and **Read the full article** open in your browser after you confirm |

## Network hosts

| Host | When | Why |
|---|---|---|
| `store.steampowered.com` | always | `api/appdetails`, `ajaxappreviews`, the Deck report, and the title search for shortcuts |
| `api.steampowered.com` | always | `ISteamNews/GetNewsForApp` (the two developer feeds) |
| `hasheous.org` | Look up emulated games | Title search (MCP), `Lookup/ByHash`, game records, and the IGDB proxy with your key |
| `api.igdb.com` | Look up emulated games | Search and game data with your own IGDB account |
| `id.twitch.tv` | Look up emulated games | Exchanges your IGDB Client ID and Secret for an access token (in a form body, never in a URL) |
| `www.perfectly-nintendo.com`, `perfectly-nintendo.com` | Look up emulated games | The update history of Switch games. Links and redirects are followed only within these two hosts |

Images come from Steam's CDN (`@steam-media`), `images.igdb.com` (IGDB covers and screenshots) and
`hasheous.org` (logos); video only from Steam's CDN. A request that carries a key or token refuses
every redirect. Log lines name a request by host and path, never its query, and never contain a key
or token.

### What is sent where

- The Steam app ID of the game you open is sent to `store.steampowered.com` and
  `api.steampowered.com`, with the Steam client's language and region.
- For a non-Steam shortcut in your library, its title is sent to Steam's store search. With **Look
  up emulated games** on, the title and the system's name are also sent to `hasheous.org` and
  `api.igdb.com`, and a Switch game's title to `perfectly-nintendo.com`.
- Your IGDB Client ID and Secret are sent to `id.twitch.tv`, the Client ID and the access token to
  `api.igdb.com`, and a Hasheous key to `hasheous.org`, each only once you have entered it.

## What differs from the Decky version, and why

- **No Steam-page injection.** The Decky plugin found Steam's game page in the DOM, portalled its
  panel under the header, bridged gamepad focus, re-attached after page rebuilds and replayed early
  presses. On Bathysphere the host places the section (inside Steam through L3, or in Home) and owns
  focus, scrolling and the gallery's behaviour (muted autoplay, A/X/Y, fullscreen, dwell). The
  placement controls are gone, and the "placement unavailable" warning is one callout driven by
  `plugin.info().layers.l3`.
- **The Hasheous application key is not bundled.** Release builds of the Decky plugin carried
  EnhancedGV's own Hasheous key for the IGDB proxy. Bathysphere packages carry no build-time secrets
  (SPEC §9.3), and Hasheous gives keys to registered applications only. Without a key you enter, the
  proxy is not used: emulated games get Hasheous' description and logo, and IGDB artwork needs your
  own IGDB account.
- **One modal.** "Open store view" is the plugin's only modal (SPEC §5.3), so a review or post opened
  inside it replaces its content and gets a **Back** button; B closes the whole modal.
- **Leave unmatched** empties the store panel instead of removing it: a section cannot hide itself
  for one game.
- **Formatting is the host's.** Bathysphere formats dates and numbers in the device locale, one
  value per node, so "900 up / 100 down" is two texts and section subtitles carry plain text.
  Host-drawn setting labels come from the manifest and are English.
- **AVIF store images** are rewritten to their JPEG/PNG twins: rich text keeps only a `<picture>`'s
  `<img>` and drops `srcset`.
- **Steam's BBCode** is converted by the plugin (the host's converter lacks the forms Steam's editor
  writes now), and the host still sanitises the result.
- **Updates** come from Bathysphere's catalog, so the self-updater, the version picker, "What's new"
  and the beta channel are gone. Patch notes come from the bundled `CHANGELOG.md`.
- **Troubleshooting** shows what the plugin can see: status, the last error, the store language,
  the last fetch, the state of each data part, the layers and the match source. Placement,
  navigation, codec, sanitiser and TLS checks belong to the host and show on the plugin's page in
  Home.
- **Store language and country overrides** (an `auto` value in the Decky settings file with no UI)
  are not offered: they always follow the Steam client.
- **No migration** of the Decky install's saved matches and IGDB credentials
  (`~/homebrew/settings/EnhancedGV/`): matches are made again, and an IGDB account must be entered
  again.
- **Requests** carry Bathysphere's `User-Agent`, not a browser-like one, and at most 6 run at once
  (hostd allows 8). A game page's store data is fetched ahead of its section only once the page has
  stayed open for half a second, and only for the newest page, so scrolling through the library
  does not spend the plugin's call budget. Store details too large to arrive inline (Steam sends the
  long description twice) are saved to a file and read back.
- **Long text is cut to what one rich-text block may hold** (SPEC §6.3: about 2,000 parsed nodes,
  50 images, 10 clips, 256 KiB). In an About section, images past the 50th and clips past the 10th
  are left out and the text kept; past the budget the text ends with "…". A long post or review is
  cut the same way (a post keeps its **View online** button). The original drew all of it.
- **Values from replies are bounded** before they reach the panel: names and labels to 1 KiB, other
  text to 4 KiB, lists to 64 entries, the update history to the 10 posts asked for, review times and
  counts to valid numbers, and media URLs to the form Bathysphere accepts. A link Bathysphere could
  not open (an IP address, a local name) gets no button. A panel that would still break a UI limit
  says "Couldn't draw the store panel" instead of staying on its placeholder.
- **The disk cache checks what it reads**: an entry of the wrong shape is fetched again, and one
  dated in the future (written while the clock was ahead) is not trusted as fresh.

Not ported at all: the trailer connectivity probe, the sanitiser self-test, the codec row, TLS
context discovery (hostd makes every connection), the self-updater with its version list and
"What's new", and the beta channel.

## Build, test and install

Requirements: Node 22 and the Bathysphere repository. The build uses the repository's esbuild,
TypeScript and `@types/node`, and imports `@bathysphere/sdk` from `packages/sdk/src`; nothing is
installed for this plugin.

```sh
cd plugins/enhancedgv
npm run typecheck                       # tsc --noEmit for src/ and test/
npm run build                           # dist/: manifest.json, main.js, assets/, README.md, CHANGELOG.md, LICENSE
npm test                                # builds dist/ and the tests, then node --test against the fake host (vm mode)
BATHYS_FAKE_HOST_MODE=native npm test   # the same against target/debug/bathys-runtime
node scripts/build.mjs --pack           # also writes enhancedgv-0.22.0.bpk
npm run clean                           # removes dist/, .test-out/ and the .bpk
```

The tests answer every request from fixtures, so they run without a connection. Each ends with the
same checks: no invalid tree or protocol problem, no error line from the plugin (the SDK drops an
invalid pushed tree with only such a line), no unhandled promise rejection, failed invoke or crash,
no secret in a log line or a tree, and no query string in a log line. The fake host does not
sanitise rich text, so the document limits are checked against a model of hostd's parser
(`test/limits.test.ts`).

To install the package on a device running Bathysphere, as a developer-mode local package:

```sh
bathys settings set developerMode on
bathys install --file enhancedgv-0.22.0.bpk
```

Bathysphere then asks for consent to the permissions and network hosts (in the terminal or in
Home).
