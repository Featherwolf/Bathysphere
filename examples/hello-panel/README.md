<!-- SPDX-License-Identifier: BSD-3-Clause -->
# Hello Panel

The smallest useful Bathysphere plugin: one panel with a toggle, a slider and a button, whose
values are kept in storage.

Robustness label: "Runs outside Steam". The plugin contributes only a panel (Bathysphere's own UI,
L1) and asks only for `storage` (L1), so nothing in it depends on Steam's internals.

## What it demonstrates

- `definePlugin` with `activate` (loads the stored values before the first render) and one panel
  render function (`src/main.tsx`).
- `<Toggle>` and `<Slider>` (with `valueLabel` and `notches`) whose `onChange` handlers are plain
  functions. After each handler the SDK renders the panel again by itself; no refresh call needed.
- `host.storage` (permission `storage`): the values survive the sandbox stopping, which Bathysphere
  does after 60 seconds with nothing open. A second key counts sandbox starts, shown with a `<Field>`
  whose `number` the host formats in the user's locale.
- Reading stored data defensively: anything an older version (or a bug) wrote is checked, and
  invalid parts fall back to the defaults, so the tree always stays valid (a slider value outside
  its range would make the host draw an error card instead of the panel).
- A slider's `onChange` arrives once per step and is not a user activation (SPEC §5.3), so it only
  stores the value; it never launches, opens URLs or writes hardware.

## Files

| File | |
|---|---|
| `manifest.json` | one panel, permission `storage` |
| `src/main.tsx` | the plugin |
| `test/main.test.ts` | the toggle and slider, persistence across a sandbox restart, damaged stored values, Reset, and that only `storage.*` is called |

## Run it

From the repository root (the examples use the workspace's packages):

```sh
node packages/plugin-cli/dist/cli.js test examples/hello-panel              # vm, or native when bathys-runtime is built
node packages/plugin-cli/dist/cli.js test examples/hello-panel --mode vm
node packages/plugin-cli/dist/cli.js dev examples/hello-panel               # preview at http://127.0.0.1:5175/
node packages/plugin-cli/dist/cli.js pack examples/hello-panel              # io.github.featherwolf.examples.hello-panel-1.0.0.bpk
```

Inside the example, `npm test`, `npm run dev`, `npm run validate` and `npm run package` run the same
commands through `bathys-plugin`.

## Licence

BSD-3-Clause, see `LICENSE`.
