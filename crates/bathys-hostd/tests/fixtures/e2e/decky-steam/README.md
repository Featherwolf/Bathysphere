<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# E2E Decky Steam

The end-to-end test fork of bathys-hostd's Steam writes and registrations (`tests/e2e_decky_steam.rs`): a
Decky-style React frontend built with `bathys-plugin build --decky` that registers for Steam's app lifetime
notifications and sets a game's resolution through `SteamClient`.
