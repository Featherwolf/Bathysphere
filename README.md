# Bathysphere

A plugin platform for Steam's gaming mode (SteamOS, Bazzite, CachyOS Handheld and other gamescope
sessions), built to keep working when Steam updates.

> **Status: pre-alpha, under construction.** Nothing here is ready to install yet.

Created and maintained by [Featherwolf](https://github.com/Featherwolf).

## The idea

Each feature runs on the most stable layer that can deliver it:

| Layer | What it is |
|---|---|
| L0 | Below Steam: SteamOS Manager, power-profiles-daemon and hardware providers for hardware, gamescope for looks, the files Steam reads (artwork, shortcuts), `steam://` links |
| L1 | Bathysphere's own UI outside Steam: a Home app in your library, an overlay, a phone UI |
| L2 | A thin layer inside Steam that uses only the Steam APIs that stayed stable for a year (checked against every Steam beta) |
| L3 | Optional deep integrations inside Steam (Quick Access tabs, game-page sections, pages). These may pause after a Steam update; the rest keeps working |

Plugin code never runs inside Steam. Each plugin runs in its own sandbox (QuickJS in WebAssembly,
inside bubblewrap, Landlock and seccomp) and can do only what its permissions allow. Plugins
describe their UI as data, and Bathysphere draws it wherever it is healthy on your device. The
store shows how robust each plugin is: "Runs outside Steam", "Uses Steam's stable API" or
"May pause after Steam updates".

Planned (SPEC Phase D): Decky plugins run as forks, their React frontends in the plugin sandbox and their
Python backends as native CPython inside bubblewrap, Landlock and seccomp, with Decky's APIs provided by
Bathysphere. Each fork's porting report lists what does not work yet.

Bathysphere runs as your user, and plugins never run as root. A planned optional helper runs only
administrator actions of reviewed kinds that an administrator approved, each shown in full the first time.

## Repository

- `docs/spec/SPEC.md`: the build specification every component follows
- `crates/`: the host, sandbox, runtime, store client, overlay and CLI (Rust)
- `packages/`: the plugin SDK, renderers, in-Steam shim and author tools (TypeScript)
- `tools/`: the Steam compatibility CI and the catalog review pipeline

## Licence and legal

The host is GPL-2.0-or-later; the SDK and author tools are MIT; the plugin template and examples
are BSD-3-Clause. See `LICENSING.md`.

Bathysphere is provided as is, without warranty, and is not affiliated with Valve or Steam Deck Homebrew. Read
`DISCLAIMER.md` before using it, and `PRIVACY.md` for what it sends over the network (no telemetry).
Steam, Steam Deck and SteamOS are trademarks of Valve Corporation.

## Support

If Bathysphere is useful to you, you can support its development on
[Ko-fi](https://ko-fi.com/feather_wolf). Donations are thanks, not purchases: every build,
update and feature stays free for everyone, with no donor-only versions or perks.
