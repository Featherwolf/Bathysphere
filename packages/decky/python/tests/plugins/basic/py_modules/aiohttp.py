# SPDX-License-Identifier: MIT
# A vendored aiohttp: the bridge's stand-in must be the one imported.
raise ImportError("the plugin's own aiohttp was imported, not the stand-in")
