# SPDX-License-Identifier: GPL-2.0-or-later
"""bathys_compat: Bathysphere's L2 contract CI (SPEC §7).

Builds the L2 contract from Steam client builds (via SteamTracking) and @decky/ui's
typings, replays it over a year of builds, gates changes in CI, emits the TypeScript
contract module for the shim and lints shim source against it.
"""
__version__ = "1.0.0"
