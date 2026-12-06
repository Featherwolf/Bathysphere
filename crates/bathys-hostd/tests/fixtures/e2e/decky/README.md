<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# Device Test Plugin

The end-to-end test fork of bathys-hostd (`tests/e2e_decky.rs`): a Decky-style React frontend built with
`bathys-plugin build --decky` and its Python backend, with a route page its Quick Access tab opens and whose Back
button closes it (under a bar with the plugin's icon, `assets/icon.png`), and a game-page section drawn from the section's ctx. Through
`SteamClient` it registers for Steam's app lifetime notifications and sets a game's resolution to Default, a reviewed
write, on a press and 5 s after one. The release workflow packs it as the release's test plugin for
`docs/device-test.md`.
