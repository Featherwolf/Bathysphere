<!-- SPDX-License-Identifier: BSD-3-Clause -->
# Example plugins

Five small Bathysphere plugins, each showing one part of the host API (SPEC v1.1) the way a real
plugin should use it, with tests that run under `@bathysphere/fake-host` in both its `vm` and
`native` modes, and a package that `bathys-plugin pack` builds. To start a plugin of your own, use
`bathys-plugin create` (the template in `../template`), not a copy of an example: the examples'
`tsconfig.json` files extend this repository's base options.

| Example | Demonstrates | Robustness label |
|---|---|---|
| [`hello-panel`](hello-panel/) | a panel, a toggle and a slider, values kept in `storage` and checked when read back | "Runs outside Steam" |
| [`game-notes`](game-notes/) | a game-page section and a Quick Access tab (L3) with Home as their L1 fallback; `steam.apps.read`, `storage` per game, a confirm, a modal | "May pause after Steam updates" |
| [`tdp-presets`](tdp-presets/) | `system.performance`: the Steam-owned TDP written only from a press, with read-back; per-game and charger `system.profiles` rules; power-manager conflicts; no hardware writes outside the spec's rules | "Runs outside Steam" |
| [`store-media`](store-media/) | Phase B nodes: remote images and trailers from `@steam-media`, a `mediaGallery`, a `richText` description fetched with `net.fetch` from a declared host | "Runs outside Steam" |
| [`launch-env`](launch-env/) | `steam.apps.launchOptions` with declared variables and an argument, a confirm dialog, and "Run this yourself" instruction cards for an install step | "Uses Steam's stable API" |

The label comes from the highest layer a manifest declares (SPEC §3.3, §3.4): panels, commands,
settings and instructions are L1, the library on disk and hardware backends L0, launch options L2,
and Quick Access tabs, game-page sections and library menu entries L3. `bathys-plugin validate`
prints it.

## Checking them

```sh
node examples/scripts/check.mjs                      # every example and every template variant
node examples/scripts/check.mjs tdp-presets          # one example
node examples/scripts/check.mjs template --mode vm   # the template only, vm mode only
```

For each example this runs `bathys-plugin validate` (bathys-proto's validator compiled to wasm,
the package checks and, when present, tools/review), the example's tests through `bathys-plugin
test` in `vm` and `native` mode (native when `cargo build -p bathys-runtime` has been run; it uses
the newest build), `bathys-plugin pack`, and `tsc` for `src/` and `test/`, and it checks that the
README's "Robustness label" line matches what validate computes. For the template it first creates
a project from each variant (`BATHYS_TEMPLATE_DIR=template bathys-plugin create`). Every example
also has `npm test`, `npm run dev`, `npm run validate` and `npm run package` scripts that call
`bathys-plugin`.

`scripts/make-icons.mjs` draws the examples' and the template's icons (64x64 PNG, committed).

## Licence

BSD-3-Clause (`../LICENSES/BSD-3-Clause.txt`), like the template, so you can copy from them freely.
