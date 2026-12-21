<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# Porting a Decky plugin to Bathysphere

A Bathysphere version of a Decky plugin is a fork. Your React frontend and Python backend run as they are, in
Bathysphere's sandbox, and Bathysphere stands in for Decky's APIs. Most ports need a manifest and a few changes. This
page says what changes and why; [SPEC](spec/SPEC.md) §5.5, §5.6, §6.8 and §6.9 have the details.

## 1. Add a manifest

Put `manifest.json` next to `plugin.json`. The end-to-end test fork is a worked example:
[`crates/bathys-hostd/tests/fixtures/e2e/decky`](../crates/bathys-hostd/tests/fixtures/e2e/decky) has a Quick
Access panel, a page, a game-page section and a Python backend.

```json
{
  "manifestVersion": 1,
  "id": "io.github.you.myplugin",
  "name": "My Plugin",
  "version": "1.0.0",
  "description": "What it does, in one line.",
  "authors": ["You"],
  "license": "BSD-3-Clause",
  "api": "^1.2",
  "backend": "main.py",
  "upstream": { "repo": "https://github.com/you/myplugin", "commit": "<the Decky commit you forked>" },
  "contributes": {
    "quickAccessTabs": [{ "id": "main", "title": "My Plugin" }],
    "routes": [{ "id": "board", "title": "Board", "path": "/myplugin/board/:appid" }],
    "gamePageSections": [{ "id": "store", "title": "Store" }]
  },
  "permissions": ["network", "storage"],
  "network": [{ "host": "api.example.com", "reason": "Why the plugin needs it" }]
}
```

- `quickAccessTabs` `main` is your `definePlugin` `content`.
- Each `routerHook.addRoute(path, …)` needs a `routes` entry with the same `path`.
- What you added to Steam's game page goes in `gamePageSections: { store: Store }` in what your `definePlugin`
  callback returns, one `gamePageSections` entry each. Your component gets `{appid, name, isShortcut, installed}` as
  props.
- Your backend can't reach Steam's folders. For the shader cache and Proton data, call
  `bathysphere.call("steam.storage.usage", {"kind": "compatData"})` and `"steam.storage.clear"` (permission
  `steam.storage`; one call with every app you clear: the user confirms them in one dialog). For Steam's boot and
  suspend animations, `"steam.movies.set"` with a webm under your `DECKY_PLUGIN_RUNTIME_DIR` as `decky/runtime/<path>`
  (permission `steam.movies`), instead of a link in `~/.steam/root/config/uioverrides/movies`.
- Your backend can't reach the system D-Bus. For Bluetooth, call `bathysphere.call("system.bluetooth.get", {})` (the
  adapter and the paired devices: `address`, `name`, `icon`, `connected`, `battery`), `"system.bluetooth.set"`
  `{"powered": …}` and `"system.bluetooth.connect"` `{"address": …, "connected": …}` (permission `system.bluetooth`),
  instead of BlueZ's `org.bluez` objects. Pairing and scanning are not offered.
- An entry you added to a game's library menu goes in `libraryContextMenu: [{ "id": "art", "label": "Change artwork" }]`
  under `contributes`, and its function in `libraryContextMenu: { art: ({ appid }) => Navigation.Navigate(…) }` in what
  your `definePlugin` callback returns. It gets a section's props.
- `upstream` gives the fork Decky's look in Steam (`look: "elements"`): your own elements, styles and CSS.

## 2. Build, check, install

From a Bathysphere checkout (`npm ci && npm run build`), in your fork:

```sh
npx bathys-plugin build --decky     # dist/
npx bathys-port-check .             # what to change (section 7)
npx bathys-plugin pack --decky      # <id>-<version>.bpk
```

On the device:

```sh
bathys settings set developerMode on
bathys install --file <id>-<version>.bpk
```

`bathys install` shows what the plugin asks for, and the user agrees to it.

## 3. What works as on Decky

**Components.** In Steam, `@decky/ui` components are drawn as Steam's own:

| Decky | In Steam |
|---|---|
| `DialogButton` (`Primary`, `Secondary`), `Focusable`, `Field`, `ToggleField`, `Toggle`, `DialogCheckbox`, `SliderField`, `Dropdown`, `DropdownItem`, `TextField`, `Spinner`, `SteamSpinner`, `ProgressBar`, `ProgressBarWithInfo`, `ProgressBarItem`, `Marquee`, `Tabs`, `SidebarNavigation`, `ScrollPanelGroup`, `DialogBody`, `DialogBodyText`, `DialogHeader`, `DialogSubHeader`, `DialogFooter`, `DialogControlsSection`, `DialogControlsSectionHeader` | Steam's component of that name |
| `PanelSection`, `PanelSectionRow`, `ButtonItem`, `Button`, `SimpleModal` | rebuilt from Steam's components and classes |
| `showModal(<ConfirmModal/>)`, `showModal(<ModalRoot/>)` | Steam's dialog, under a bar with your icon and name |
| your HTML and SVG, `style`, `className`, react-icons | as you wrote them |

Home and the web UI draw the same components as Bathysphere's own controls.

**Navigation.**

| Call | What happens |
|---|---|
| `Navigation.Navigate(path)` | your route's page opens, or one of Steam's pages: `/library/app/:appid`, `/library`, `/library/home`, `/store`, `/settings/:page`, `steam://nav/games/details/:appid`, `steam://store/:appid`. Any other path does nothing. Needs a press. |
| `Navigation.NavigateBack()` | your open page closes |
| `Navigation.CloseSideMenus()` | Steam's side menus close. Needs a press. |
| `Navigation.NavigateToExternalWeb(url)`, `window.open(url)` | Bathysphere asks the user before it opens the link. Needs a press and `ui.openUrl`. |
| `Router` | the same as `Navigation`. `RunningApps` is `[]`; other methods do nothing. |
| `useParams()` | the route's `:params` |
| `routerHook.addPatch("/library/app/:appid", …)` | accepted, not run: use `gamePageSections` |

**Other APIs.** `callable`, `call` and `callPluginMethod` reach your Python backend, and `addEventListener` its events.
`toaster.toast` shows a toast (title and body). `fetch` and `fetchNoCors` fetch over https from the hosts in
`network`. `localStorage` is kept for you. `SteamClient` methods work when they are on the
[plugin-callable list](../crates/bathys-steam/plugin-callable.json). `SteamClient.Apps.SetCustomArtworkForApp` and
`ClearCustomArtworkForApp` change a game's artwork; the
second only undoes your plugin's own change. `IconsModule`'s icons draw nothing. `appStore` (`GetAppOverviewByAppID`, `GetAppOverviewByGameID`, `allApps`)
and `SteamClient.Apps.RegisterForAppDetails` know the installed games: name, size, play time, compatibility tool. `.scss` and `.sass` files are compiled. Decky's class maps (`staticClasses` and the
rest) give Steam's class names in Steam.

## 4. What falls back

- A component Bathysphere doesn't draw (`ReorderableList`, `ColorPickerModal`): drawn as a `div` with its children.
- A Steam component a Steam build doesn't have where Bathysphere looks: drawn as a `div`. Bathysphere's health report
  names it ("drawn as a div: …"). Today that is `Tabs`, the spinners, progress bars and `Marquee`
  on Steam's Vite builds (the beta; stable Steam is built with webpack).
- A class map a Steam build doesn't have: its class names stay as written ("class tokens as written: …").
- The tab's title is your plugin's name. A `titleView` with a component in it, such as a button, is drawn above your
  panel; one in plain elements and a JSX `title` aren't drawn. A toast's icon is dropped.
- `showContextMenu` opens your `Menu` in Steam's context menu, under a bar with your plugin's name. Choosing a
  `MenuItem` runs its `onSelected` and closes the menu; B runs the `Menu`'s `onCancel`. Steam has no submenu
  Bathysphere can use, so in Steam a `MenuGroup` shows its label as text, with its items after it. A `MenuItem` outside a `Menu` is a button in Steam: Steam's own needs a menu around it.
- Not available yet; each throws `ENOTSUP`: `findModule*`, `findInReactTree`, `afterPatch` and the other patch
  helpers, `createPortal`, `openFilePicker`, `getFocusNavController`, `addGlobalComponent`,
  `executeInTab`, `injectCssIntoTab`, `Intl` beyond `DateTimeFormat` and `NumberFormat` (and in those a time zone by
  name, compact notation and units), `Audio`, `XMLHttpRequest`, `getComputedStyle`, a ref's `click()`,
  `getContext()` and `innerHTML` (except a `style` element's). There is no `WebSocket`.
- Refs: `focus()`, `scrollIntoView()`, `play()` and the like go through Bathysphere; sizes and positions are up to a
  tenth of a second old. `IntersectionObserver` and `ResizeObserver` report from those, for elements that have a
  ref or whose parent has one. A tree takes 100 refs, so don't
  give every item of a long list one.
- `appStore` and app details leave out what Bathysphere doesn't know, such as cloud status, launch options and release
  dates: those fields are `undefined`. A game that isn't installed is known only to a section on its own page.
  `RegisterForAppDetails` calls back once. `appDetailsStore` and `collectionStore` aren't there.
- `MutationObserver` never reports: it can't see Steam's elements.
- `LocalizationManager` has Steam's language but none of its texts: give each text you look up a fallback.

## 5. Permissions, consent and presses

A plugin can use only what its manifest lists and the user agreed to at install. Asking for more later asks again.

| You use | Manifest |
|---|---|
| a Python backend | `backend` |
| `fetch`, `fetchNoCors` | `network`, with each host in `network` |
| `localStorage` | `storage` |
| `toaster.toast` | `notifications` |
| `NavigateToExternalWeb`, `window.open` | `ui.openUrl` |
| `SteamClient` methods | `steam.shim` and the method's own permission; a write also a `steamWrites` entry |
| `SetCustomArtworkForApp`, `ClearCustomArtworkForApp` | `steam.artwork`; for the first also `files.plugin`, and `steam.apps.read` for games not installed |
| `appStore`, `collectionStore` (the hidden collection), `RegisterForAppDetails` | `steam.apps.read`, and `steam.shortcuts.read` for non-Steam games; games not installed here and their store tags, review scores and Deck ratings while Steam runs |
| files under your plugin's folder | `files.plugin` |

Some actions need a press: the user pressing one of your controls in the last 2 seconds. Opening a page or a link,
`CloseSideMenus`, fullscreen, sound from a video, and `focus()` or `scrollIntoView()` from code all need one. A
`SteamClient` write needs your plugin open or a press. After the user closes one of your dialogs, the next one needs
a press.

## 6. Your CSS

Your `<style>` elements, styles you add to `document.head` and imported `.css` files are checked when Bathysphere draws
them. What is kept:

- style rules, nesting, `@keyframes`, `@media`, `@supports`, `@layer` and `!important`;
- `url()` of `data:` images, and of images in your package written as `asset:<path>`.

What is dropped:

- other at-rules: `@import`, `@font-face`, `@container`, `@property` and the rest;
- selectors that look outside your plugin, such as `:root`;
- a few properties: `will-change`, `container*`, `anchor*`, `view-transition-name`, scroll and view timelines,
  `marker*` and `-webkit-text-security`.

Your CSS applies only inside your plugin's own area. Rules aimed at the rest of Steam do nothing. A stylesheet may be
256 KiB, and all of a plugin's 512 KiB.

Costly effects have a budget in each of your areas. Over it, the extra effects are turned off and logged:

| Effect | At most |
|---|---|
| `backdrop-filter` functions and `mix-blend-mode`s | 4 |
| `blur()` and `drop-shadow()` in filters | 64 |
| elements with a 3D transform or `mask-image` | 64 |
| elements with any other `filter` | 256 |
| a blur radius | 64px |
| shadows in one `box-shadow` or `text-shadow` | 8 |
| elements with a `text-shadow` | 128 |
| dashes in a stroke / in the area | 1,000 / 10,000 |
| painted area (a gradient counts 4) | 16 times the area |

## 7. The port checker

`bathys-port-check <fork-dir>` builds your fork, runs it and reports:

- **Unsupported**: what throws `ENOTSUP` or is refused, with the file and line;
- **Falls back in Steam**: components drawn as a `div` and class maps left as written;
- **Dropped by hostd's checks**: elements, attributes and CSS Bathysphere drops;
- **Turned off by the paint budget**: effects over the limits in section 6.

It draws each Quick Access tab, page and game-page section once, for game 570, without your Python backend, so it
can't see what draws from the backend's answers. If your `definePlugin` callback throws, nothing draws and the report
says why. The paint budget is measured in Chromium with Steam's components as plain boxes, so it is an estimate;
without Playwright's Chromium that section is skipped. It exits 0 when it finds nothing, 1 when it does and 2 when the
build fails. `--json` prints the report as JSON. [`tools/port-check`](../tools/port-check) has the code.
