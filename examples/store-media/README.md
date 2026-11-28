<!-- SPDX-License-Identifier: BSD-3-Clause -->
# Store Media

A game's store page inside Bathysphere: the header image, the trailers, a gallery of trailers and
screenshots, genres, a few facts and the description, for the game on screen or one you pick.

Robustness label: "Runs outside Steam". Its permissions are `network` (L1) and `steam.apps.read`
(L0: Steam's files), and its only surface is a panel in Bathysphere's own UI (L1). Media hosts in
`media` are not a layer and `@steam-media` needs no permission.

## Privacy

The panel sends the app ID of the game you look at (a game from your library) and Steam's language name to store.steampowered.com, one request per game.

The catalog review traces that flow from `steam.apps.list` to `net.fetch` and reports it as
`dataflow.library-to-network`: at low severity, because this section discloses it (without the
disclosure it is medium). A plugin that sends library data should say so here in the same plain
words.

Bathysphere, not the plugin, fetches the images from Valve's media servers (the `@steam-media`
group), re-encodes them and draws them; trailers play from those servers in the renderers that may
load them.

## What it demonstrates

The Phase B nodes and remote media rules (SPEC §6.1, §6.2, §6.4):

- **`net.fetch` to a declared host.** `manifest.json` lists `store.steampowered.com` under `network`
  with the `reason` shown at install, and the request URL is a literal on that host (`l=` is
  `runtime.steamLanguage`, Steam's own language name from the init message). Every failure has a
  message: no connection (`ENET`), a timeout, an answer too large (`EQUOTA`), an HTTP error, an
  answer the store marks as `success: false` (no store page), with a Try again button.
- **Remote media by URL only.** `media: {"images": ["@steam-media"], "video": ["@steam-media"]}`. The
  plugin puts URLs in the tree and never fetches them; it keeps only `https://` URLs on the group's
  hosts, without userinfo or port and at most 2,048 bytes, so nothing turns into a placeholder.
- **Nodes:** `image` (`size: "hero"`, `aspect`, `fit: "cover"`, `zoomable` with `srcFull`,
  `lazy: false`), `video` (poster, MP4/WebM or HLS sources, a DASH manifest, `autoplay` muted or off
  from a setting; renderers that cannot play it show the poster), `mediaGallery` (trailers and
  screenshots, `dwellMs`, `startIndex` kept across renders through `onIndexChange`), `richText` (the
  store's HTML description, `clamp`), `chips` (Overview, Media, About), `tags`, `field` with a
  `number` the host formats, `card` with `clampLines` and `details`, `badge` and `text` with icons,
  `row` with `wrap`, and `skeleton` while loading.
- **Rendering never waits for the network.** The first render answers at once with skeletons and
  starts the request; the answer arrives with `ctx.refresh()`. Answers are kept per game while the
  sandbox runs.
- **Staying inside the limits.** The host draws an error card for a tree over the limits, so the
  plugin checks what it got: a description over 256 KiB, with more than 50 images or 10 clips, or
  with too many tags falls back to the shorter text, and the gallery is capped so the tree stays far
  below 200 remote images.
- **Sanitising is the host's job.** The description goes to `richText` as the store sent it; hostd
  parses it with an HTML5 parser, keeps a fixed set of elements and attributes and sends renderers a
  document, never HTML. Links draw as text, because the plugin does not ask for `ui.openUrl`.

The store's answer has two shapes for trailers: older entries carry `mp4` and `webm` files, newer
ones `hls_h264` and `dash_h264`/`dash_av1` manifests. The plugin reads both. The test fixture
`test/fixtures/appdetails-570.json` follows that shape with invented text; `test/fixtures/dev.json`
serves it to the dev preview (without it, the preview shows the network error, since the fake host
answers only the requests its fixtures list).

## Files

| File | |
|---|---|
| `manifest.json` | one panel, `network` with its reason, `media` with `@steam-media`, permissions `network` and `steam.apps.read`, an autoplay setting |
| `src/main.tsx` | the panel and the request |
| `src/store.ts` | reading the store's answer: media URL checks, trailers, screenshots, the rich-text limits |
| `test/main.test.ts` | skeletons then the page, the request URL and language, the gallery and its index, URLs only on `@steam-media` hosts, the description as rich text and its fallbacks, no store page, HTTP and network errors with a retry, the game on screen, the autoplay setting, and the methods and hosts used |

## Run it

From the repository root:

```sh
node packages/plugin-cli/dist/cli.js test examples/store-media
node packages/plugin-cli/dist/cli.js dev examples/store-media --fixtures examples/store-media/test/fixtures/dev.json
node packages/plugin-cli/dist/cli.js pack examples/store-media
```

## Licence

BSD-3-Clause, see `LICENSE`.
