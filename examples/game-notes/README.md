<!-- SPDX-License-Identifier: BSD-3-Clause -->
# Game Notes

Notes per game: on each game's page in Steam, in Steam's Quick Access menu for the game you are
playing, and on the plugin's page in Bathysphere Home.

Robustness label: "May pause after Steam updates". The game-page section and the Quick Access tab
are L3 points inside Steam (SPEC §3.3), so the highest declared layer is L3. After a Steam update
they may pause until Bathysphere has data for the new build; the notes stay reachable in Home the
whole time.

## What it demonstrates

- **Two L3 surfaces and their L1 fallback.** `gamePageSections` (one instance per game, ctx
  `{appid, name, isShortcut, installed}`) and `quickAccessTabs` (ctx `{appid?}`: the game page on
  screen, else the running game, else none). While L3 is paused, Bathysphere draws the very same
  trees on the plugin's page in Home (SPEC §3.4), so the render functions assume nothing about
  where they are drawn: the Quick Access tab handles a ctx without a game, and nothing uses a
  node L3 does not draw (a `secret` text field).
- **Telling the user where things are.** The panel (L1) asks `host.plugin.info()` which layers are
  on for the plugin now (declared, enabled and healthy) and says "Paused in Steam" when L3 is off.
- `steam.apps.read`: `host.steam.apps.details(appid)` for the name of a game whose page did not
  give one, with `ENOENT` (an appid Steam does not know) handled.
- `host.storage` with one key per game (`notes:<appid>`), loaded lazily, listed with
  `storage.keys()`, every stored value checked before use, and `EQUOTA` (the 1 MiB quota) shown to
  the user while the typed text is kept.
- UI: a controlled `<TextField>` (its draft kept per surface; on L3 it is Steam's own field, so the
  on-screen keyboard works), `<ListItem>` with a `date` the host formats, `details` (Y shows the
  whole note) and an `actions.secondary` (X deletes, after a destructive `host.ui.confirm`), a
  modal (`host.ui.modal.open`) from the Quick Access tab, collapsible `<Section>`s, a `<Callout>` and
  a host-drawn `<Setting>` (newest notes first).

## Files

| File | |
|---|---|
| `manifest.json` | the section, the tab and a panel; permissions `storage`, `steam.apps.read`; one setting |
| `src/main.tsx` | the surfaces |
| `src/notes.ts` | the storage model: keys, cleaning and parsing notes, adding and removing |
| `test/main.test.ts` | adding (dates, blank and over-long notes), deleting with a confirm, the tab with and without a running game and its modal, an unknown appid, the L1 fallback with L3 paused, the setting and damaged storage, a full quota |

## Run it

From the repository root:

```sh
node packages/plugin-cli/dist/cli.js test examples/game-notes        # --mode vm or --mode native to pick one
node packages/plugin-cli/dist/cli.js dev examples/game-notes         # the preview lists the section (with an appid), the tab and the panel
node packages/plugin-cli/dist/cli.js pack examples/game-notes
```

## Licence

BSD-3-Clause, see `LICENSE`.
