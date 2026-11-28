<!-- SPDX-License-Identifier: BSD-3-Clause -->
# Launch Env

Per-game switches for an XeSS layer, written into Steam's launch options: XeSS upscaling
(`XESS=1`), frame generation (`XESS_FG=1`), the layer's log (`XESS_LOG=1|2`) and DirectX 12
(`-dx12`). The layer itself is something the user installs, following a "Run this yourself" card.

Robustness label: "Uses Steam's stable API". `steam.apps.launchOptions` sits on L2 (SPEC §3.3):
reading falls back to Steam's files, but writing goes through Bathysphere's thin layer inside Steam,
which uses only Steam APIs that stayed stable for a year. The plugin contributes only a panel and
instruction cards (L1), so nothing in it is an L3 point.

The variable names come from the host's launch-variable allowlist (SPEC §3.2; v1.1 holds the ones
OXP3Deck needs). What they do is up to the layer that reads them; the install step's download URL
and SHA-256 are placeholders on example.com that a real plugin replaces with its own release.

## What it demonstrates

- **Declared launch options.** `manifest.json` declares `launchOptions.vars` (each with an anchored
  `values` regex in Rust `regex` syntax, checked by `bathys-plugin validate` with bathys-proto) and
  `launchOptions.args`. The plugin only names those: `host.steam.apps.launchOptions.set(appid,
  {vars: {XESS: "1", XESS_LOG: null}, args: {add: ["-dx12"]}})`. Bathysphere parses and rewrites
  the string itself, keeps every word the plugin does not manage (wrappers such as `gamemoderun`,
  other arguments, a `; …` tail), reads it back and returns the new text.
- **A confirm before every write.** `host.ui.confirm` with `lines` listing each change and the
  current text; Remove all uses `destructive: true`, so focus starts on Cancel.
- **Every refusal handled and explained**: the game is running (`EBUSY`; also checked up front with
  `steam.apps.current`), L2 is off or unhealthy (`ENOTSUP`; the panel turns read only, using
  `host.plugin.info().layers.l2`), launch options Bathysphere cannot parse (the `unparsed` warning;
  writes stay off), options read from Steam's files while it runs (`fromFile`), and non-Steam
  shortcuts (never read or changed).
- **Instruction cards** (`contributes.instructions` and `<Instructions id>` nodes): an install
  with a download URL and SHA-256 and a user-level install command, a check command, and an
  administrator command (`sudo pacman …`, which must be marked `admin: true`, and the host draws
  the red "Administrator command" banner). The host builds the card from the installed manifest,
  shows Copy buttons and never runs anything; the plugin cannot change the text. The catalog
  review reports every root command as a medium finding (`manifest.instruction-admin-command`)
  for the approver to check why it is needed, so `validate` shows that one warning for this
  example: it is there to show the admin card, not a mistake. Ask for root only when nothing
  else works.
- Reading the library (`steam.apps.list`, `steam.apps.details`) for a game picker when no game is
  on screen or running.

## Files

| File | |
|---|---|
| `manifest.json` | the panel, three instruction cards, permissions `steam.apps.read` and `steam.apps.launchOptions`, the declared vars and arg |
| `src/main.tsx` | the panel and the write flow |
| `src/options.ts` | the declared names, the change between what Steam has and what the user picked, and the confirm lines |
| `test/main.test.ts` | writes with a confirm (exact params and resulting text), Cancel, unmanaged words kept, Remove all, a running game (up front and as an `EBUSY` race), L2 off (read only, `fromFile`), unparsable options, a shortcut, the instruction cards and the methods called |

## Run it

From the repository root:

```sh
node packages/plugin-cli/dist/cli.js test examples/launch-env
node packages/plugin-cli/dist/cli.js dev examples/launch-env
node packages/plugin-cli/dist/cli.js pack examples/launch-env
```

## Licence

BSD-3-Clause, see `LICENSE`.
