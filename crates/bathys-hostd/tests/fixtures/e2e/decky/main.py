# SPDX-License-Identifier: GPL-2.0-or-later
"""The backend of bathys-hostd's end-to-end test fork (tests/e2e_decky.rs), written as a Decky backend is."""
import urllib.request

import decky


class Plugin:
    async def hello(self, who):
        return f"hello {who} from {decky.DECKY_PLUGIN_NAME}"

    async def tick(self):
        await decky.emit("ticked", 1, "one")

    async def big(self, n):
        return "x" * n

    async def fetch(self, url):
        try:
            with urllib.request.urlopen(url) as r:
                return r.read().decode()
        except Exception as e:
            return f"refused: {e}"
