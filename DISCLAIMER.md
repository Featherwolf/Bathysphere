# Disclaimer

**Bathysphere is provided "as is", without warranty of any kind.** The licences in `LICENSES/`
(GPL-2.0-or-later sections 11 and 12, MIT, BSD-3-Clause) exclude warranties and limit liability to
the extent the law allows. This file explains in plain words what that means for you.

## Not affiliated with Valve

Bathysphere is an independent project. It is not made, endorsed, sponsored or supported by Valve
Corporation. Steam, the Steam logo, Steam Deck and SteamOS are trademarks and/or registered
trademarks of Valve Corporation in the U.S. and/or other countries. Other names may be trademarks
of their owners. Bathysphere uses these names only to say what it works with.

Bathysphere is not affiliated with Steam Deck Homebrew or Decky Loader. It runs Decky plugins by
implementing Decky's plugin interfaces independently; no Decky code is included.

## You use it at your own risk

- **Steam can change at any time.** Features that run inside Steam (layers L2 and L3) may stop
  working, misbehave or pause after a Steam update. They are off by default.
- **Turning on in-Steam features opens Steam's debug port.** While it is open, any program running
  as your user can control Steam. Valve does not support modifying the Steam client this way.
  You are responsible for following the Steam Subscriber Agreement and any other terms that
  apply to you.
- **Hardware controls** (TDP, GPU clocks, fan, charge limits) stay within the ranges your device's
  backends allow, and are applied only through SteamOS Manager, power-profiles-daemon or a hardware
  provider you install. Changing them can still affect stability, battery life and temperature.
- **Root actions.** With Bathysphere's optional helper installed, a plugin can ask to run the commands
  it declared as administrator. Each runs only after you approve that exact command with your password;
  read it before you approve.
- **Plugins are written by third parties.** Each one runs in its own sandbox with only the
  permissions you approve, and catalog submissions are reviewed before they are published.
  Neither the sandbox nor the review can guarantee that a plugin is safe, correct or fit for
  your purpose. The plugin's author is responsible for the plugin.
- **Keep backups** of anything you care about. Bathysphere never edits Steam files it did not
  create, with the exceptions `docs/spec/SPEC.md` documents (artwork and a non-Steam shortcut,
  on request).

## No telemetry

Bathysphere does not collect usage data. See `PRIVACY.md`.
