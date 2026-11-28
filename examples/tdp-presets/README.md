<!-- SPDX-License-Identifier: BSD-3-Clause -->
# TDP Presets

Quiet, Balanced and Performance TDP presets you press, with the value the device reports back;
per-game and charger rules for the boost limit and energy mode that Bathysphere applies by itself;
and the other power managers on the device that would fight them.

Robustness label: "Runs outside Steam". Every permission it asks for (`system.info`,
`system.performance`, `system.profiles`, `steam.apps.read`) is served below Steam (L0: steamos-manager,
power-profiles-daemon, a hardware provider, Steam's files), and its only surface is a panel in
Bathysphere's own UI (L1). Adding a `quickAccessTabs` entry would put it in Steam's Quick Access
menu in game, at the price of the label "May pause after Steam updates" (see `examples/game-notes`).

## What it demonstrates

Hardware the way SPEC §4 and §11 let a plugin touch it:

- **The TDP is Steam's.** `tdp` is a Steam-owned knob: no lease, the last writer wins, and
  Bathysphere never sets it again by itself. The plugin writes it only when the user presses a
  preset in its open panel (`system.*.set` methods need an open surface), one write at a time (the
  host allows 2 per second and one in flight, so presses that arrive meanwhile are coalesced to the
  newest), and then reads it back with `system.tdp.get` to show what the device really has.
- **Read-back.** Bathysphere reads every write back; a different value is `EBUSY` naming who changed
  it (Steam, another daemon), and the panel says so instead of pretending. A battery cap reported by
  a provider (`capped: "battery"`, `effective`) is shown as a badge. `system.hardware.get` shows the
  knob's backend and last read-back.
- **Never clamped.** Presets outside the device's range (from `system.tdp.get`) are drawn disabled
  with the range; the plugin never sends them, and the host would refuse them (`EINVAL`).
- **Rules instead of automatic writes.** Per-game behaviour (energy mode and boost limit while a game
  runs) and charger behaviour (energy mode on battery and on AC) are `system.profiles` rules
  (`{id, when: {app} | {power}, set: {energy?, boost?}}`). Bathysphere applies them when a game
  starts or stops and when the charger is plugged in or out, also while the plugin is stopped, and
  reports refusals in `active.failed`, which the panel lists. Rules never name the TDP (Steam-owned
  knobs cannot be in rules). The game's rule wins over the charger rules while it runs, and knobs it
  leaves out return to their defaults (SPEC §11.8); the panel says so.
- **Leases and limits.** `energy` and `boost` are leased knobs: a rule takes the lease, and another
  plugin's lease makes `system.profiles.set` fail with `EBUSY` naming it. `system.profiles.set`
  allows one call per second; a second change within a second is shown as "Saving…" and sent a
  second later, so nothing is lost.
- **Absent backends.** No TDP control, no energy daemon or no hardware provider (no boost limit) are
  `ENOTSUP`, shown as a reason, and the rest of the panel keeps working.
- **Conflicts.** `system.power.conflicts` lists other power managers from the host's table, toned
  by whether they run and would fight power limits, with the table's advice in `details`.
- **Listeners only read.** `hardware.changed` and `power.ac` (permission `system.info`) re-read and
  redraw. Nothing here writes hardware from an event, a timer, a game starting or the charger.
- Three slider settings for the preset values, drawn by the host in a collapsible section.

## Files

| File | |
|---|---|
| `manifest.json` | one panel, the four permissions, three preset settings |
| `src/main.tsx` | the panel, the TDP writes, the rules and the listeners |
| `src/rules.ts` | building and reading the `system.profiles` rules |
| `test/main.test.ts` | a preset write and its read-back, a read-back mismatch, out-of-range presets, quick presses, a device without TDP, charger rules (with the 1-per-second limit on a manual clock), a per-game rule, no provider, a foreign lease and a rule that did not apply, conflicts, and that events, games and the charger never cause a hardware write |

## Run it

From the repository root:

```sh
node packages/plugin-cli/dist/cli.js test examples/tdp-presets
node packages/plugin-cli/dist/cli.js dev examples/tdp-presets      # the fake device: 10 W in 3–15 W
node packages/plugin-cli/dist/cli.js pack examples/tdp-presets
```

## Licence

BSD-3-Clause, see `LICENSE`.
