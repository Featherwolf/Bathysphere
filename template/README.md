<!-- SPDX-License-Identifier: BSD-3-Clause -->
# Bathysphere plugin template

The starting point for a new plugin. Do not copy this directory by hand: create a project with
`bathys-plugin create` (from `packages/plugin-cli`), which assembles it, fills in the names and
checks the manifest:

```sh
npx bathys-plugin create my-plugin --author "Your Name"                         # panel (default)
npx bathys-plugin create my-plugin --author "Your Name" --template game-page
npx bathys-plugin create my-plugin --author "Your Name" --template hardware
```

`@bathysphere/plugin-cli` copies this directory into its `dist/template/` when it is built, so a
change here reaches new projects after `npm run build -w @bathysphere/plugin-cli`. To try a change
without rebuilding the CLI, point it at this directory: `BATHYS_TEMPLATE_DIR=template npx
bathys-plugin create /tmp/try-it`.

## Layout

`template.json` lists, per variant, the directories copied in order (later files replace earlier
ones):

| Directory | Holds |
|---|---|
| `common/` | `package.json` (scripts that run `bathys-plugin`), `tsconfig.json` (ES2023 and `@bathysphere/sdk/runtime-globals` only), `test/tsconfig.json`, the README for authors, `LICENSE`, `CHANGELOG.md`, `_gitignore` (becomes `.gitignore`) and `assets/icon.png` |
| `panel/` | The default: a panel with a stored press counter, a text, a slider and a toggle setting drawn by the host (`<Setting>`), a toast and a command; permissions `storage`, `notifications`; "Runs outside Steam" |
| `game-page/` | A section on every game's page and a panel listing installed games; permission `steam.apps.read`; "May pause after Steam updates" (the section is an L3 point, also shown in Home) |
| `hardware/` | A TDP slider that writes one value at a time, shows the value read back, reports `ENOTSUP` and overwrites by others, and only reads on `hardware.changed`; permissions `system.info`, `system.performance`; "Runs outside Steam" |

Each variant has `manifest.json`, `src/main.tsx` and `test/main.test.ts`, whose tests pass under
`@bathysphere/fake-host` in both its `vm` and `native` modes.

`bathys-plugin create` replaces `{{id}}`, `{{name}}`, `{{description}}`, `{{author}}`, `{{year}}`,
`{{packageName}}`, `{{sdkVersion}}`, `{{fakeHostVersion}}` and `{{pluginCliVersion}}` in text files
(JSON-escaped in `.json`, `.ts` and `.tsx` files), then sets the manifest's id, name, description
and author and the package's name, author and Bathysphere versions whatever the template spelled.
The variants' manifests carry no `source`: `create` adds it (`--source <https url>`, else the
`origin` remote of the git repository the project is created in, else a
`https://github.com/your-github-name/<dir>` placeholder that `bathys-plugin validate` reports as
`manifest.source-placeholder` until the author replaces it).

## Checking a change

```sh
node examples/scripts/check.mjs template
```

creates a project from each variant in a temporary directory and runs `validate`, `build`, its own
tests in `vm` and `native` mode (native when `bathys-runtime` is built), `pack` and `tsc` for
`src/` and `test/`.

## Licence

BSD-3-Clause (`LICENSES/BSD-3-Clause.txt`), the licence of Decky's plugin template, so authors can
start from it freely. A created project's `LICENSE` names its author and keeps the template's
copyright line; the author may relicense their own code.
