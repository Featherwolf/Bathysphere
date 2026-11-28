<!-- SPDX-License-Identifier: BSD-3-Clause -->
# {{name}}

{{description}}

A plugin for [Bathysphere](https://github.com/Featherwolf/bathysphere), the plugin platform for
Steam's gaming mode. This project started from the Bathysphere plugin template, and this README
explains how it fits together. Replace it with your plugin's own README before you publish: the
catalog shows it to users.

## Quick start

```sh
npm install
npm run dev         # preview at http://127.0.0.1:5175/ (1280x800), rebuilt and reloaded on every save
npm test            # builds, then runs test/*.test.ts against @bathysphere/fake-host
npm run validate    # manifest, package files, bundle, and permissions against host.* calls
npm run package     # writes {{id}}-<version>.bpk
npm run typecheck   # tsc for src/ (sandbox globals only) and test/ (Node)
```

Each script runs `bathys-plugin` from `@bathysphere/plugin-cli`. In the preview, the arrow keys
move focus, Enter is A, Escape is B, X and Y run a focused node's actions and Q/E switch tabs. A
gamepad works too. Click the frame first to give it the keyboard.

## Files

| Path | What it is |
|---|---|
| `manifest.json` | What the plugin contributes (panels, game-page sections, Quick Access tabs, commands, settings) and which permissions it asks for. Packed byte for byte. |
| `src/main.tsx` | The plugin. `bathys-plugin build` bundles it and its dependencies into one ES module, `main.js`. |
| `assets/` | Images (png, jpg, webp) and data (json, txt, cube) shipped in the package, at most 20 MiB. |
| `test/` | Tests that `npm test` runs with Node's test runner against a fake host. |
| `tsconfig.json`, `test/tsconfig.json` | Type checking for the plugin (sandbox globals only) and for the tests (Node). |
| `README.md`, `LICENSE`, `CHANGELOG.md` | Packed too. The catalog requires a README and a LICENSE. |
| `dist/`, `.bathys/` | Build output and the source map. Never edit or commit them. |

## How a plugin runs

- Your code runs in Bathysphere's sandbox, QuickJS inside WebAssembly, never inside Steam. It can
  do only what its permissions allow, through `host.*` calls.
- The sandbox has ES2023, `console`, timers, `TextEncoder`/`TextDecoder`, `atob`/`btoa`,
  `structuredClone`, `URL` and `URLSearchParams`. There is no DOM, no Node API, no `fetch` (use
  `host.net.fetch`), no `Intl`, no `eval` and no `import()`. `tsconfig.json` declares exactly these
  globals (`@bathysphere/sdk/runtime-globals`), so `npm run typecheck` catches the rest.
- Bathysphere starts the sandbox when one of your surfaces opens or a command runs, and stops it
  after 60 seconds with nothing open. Module variables last while it runs. Keep anything that must
  survive in `host.storage`.
- `definePlugin({...})` registers everything: `activate` (once at start, 5 s), one render function
  per contributed surface, `commands`, and `onSettingsChanged`.

## Drawing UI

A render function returns a tree of nodes (`<Panel>`, `<Section>`, `<Button>`, `<Toggle>`,
`<Slider>`, `<List>`, `<Image>`, …), and Bathysphere draws it in Bathysphere Home, the overlay, the
phone UI and, where you contributed a Quick Access tab or a game-page section, inside Steam. You
never write HTML or CSS, and every node works with a gamepad.

- Handlers (`onClick`, `onChange`, …) are plain functions. After one runs, the SDK renders your
  open surfaces again by itself.
- For changes that come from timers or events, call `ctx.refresh()` (one surface) or `refresh()`
  (all of them).
- A render must answer within 5 seconds. If data takes longer, return `<Skeleton shape="lines" />`
  and call `ctx.refresh()` once the data is there.
- Format dates and numbers with the `date` and `number` props: `<Text text="Saved {}" date={unixSeconds} />`.
  Bathysphere formats them in the user's language.
- The SDK checks every tree with Bathysphere's own rules before sending it, so a mistake fails your
  render with a clear message instead of showing an error card.

The SDK README (`node_modules/@bathysphere/sdk/README.md`) lists every node, prop and host call.

## Settings and storage

- **Settings** are declared in `manifest.json` (`toggle`, `slider`, `select` or `text`). Bathysphere
  stores them and draws their controls on your plugin's page in Home. A `<Setting key="…" />` node
  draws the same control inside your own surface. Your code reads the values in
  `activate({ settings })` and `onSettingsChanged`, and cannot change them itself: the user does.
- **Storage** (`host.storage`, permission `storage`) holds your plugin's own data as JSON: at most
  512 KiB per value and 1 MiB in total. Check stored values before trusting them, because an older
  version of your plugin may have written them.

## Permissions, layers and the store label

Every `host.*` call needs its permission in `manifest.json` (`storage`, `notifications`,
`steam.apps.read`, `system.performance`, …). Users accept all of them at install, so ask only for
what you use: `npm run validate` warns about calls without their permission and permissions
nothing uses. An update that adds a permission asks the user again.

Each permission and contribution sits on a layer, and the highest one decides the label the store
shows:

| Label | When |
|---|---|
| Runs outside Steam | Only Bathysphere's own UI (panels, commands, settings) and files or services below Steam (the library on disk, hardware). |
| Uses Steam's stable API | Something that needs Bathysphere's thin layer inside Steam, such as changing launch options. |
| May pause after Steam updates | Quick Access tabs, game-page sections or library menu entries inside Steam. After a Steam update they may pause until Bathysphere supports the new build. While paused, the same trees still appear on your plugin's page in Home. |

`npm run validate` prints the label your manifest gets.

## Testing

`npm test` builds the plugin and runs `test/*.test.ts` with `node:test`. Each test starts the
built plugin in `@bathysphere/fake-host`, which answers `host.*` calls like Bathysphere does, from
an in-memory device:

```ts
const host = await FakeHost.start({ pluginDir: process.env.BATHYS_PLUGIN_DIR!, fixtures: { storage: { presses: 3 } } });
const panel = await host.render("panel", "main");
await host.click("Press");    // a button by label; also change(), submit(), action(), command()
await host.settle();          // the re-rendered tree arrives after the handler's reply
assert.equal(host.state.storage.get("presses"), 4);
await host.stop();
```

FakeHost uses the native runtime when Bathysphere's `bathys-runtime` is built, else a `node:vm`
sandbox with the same globals. `bathys-plugin test --mode vm` (or `--mode native`) picks one.
Fixtures describe the device: settings, storage, the Steam library, hardware knobs, network
responses and scripted answers for dialogs. See the fake-host README for all of them.

## Publishing

1. Raise `version` in `manifest.json` (and `package.json`), and add a `CHANGELOG.md` entry.
2. Set `source` in `manifest.json` to your repository's `https://` URL.
   If `package.json` names the `@bathysphere/*` packages with `file:` paths (a project created
   from a Bathysphere checkout), change them to version ranges: the catalog builds with `npm ci`
   from the public registry.
3. `npm run validate`, `npm test`, then `npm run package`. The `.bpk` is reproducible: the same
   sources give the same bytes, which the catalog's rebuild check relies on. The bundle is not
   minified, because reviewers read it.
4. To try the package on a device, turn on developer mode in Bathysphere Home and install the
   `.bpk` file. A local package always shows the full permission prompt.

## Licence

The Bathysphere plugin template is BSD-3-Clause, and so is this project as created (`LICENSE`). Your
plugin's licence is your choice: change `LICENSE`, `license` in `manifest.json` and `package.json`,
and the SPDX lines at the top of the source files. If you keep code from the template, keep its
copyright line, as BSD-3-Clause asks.
