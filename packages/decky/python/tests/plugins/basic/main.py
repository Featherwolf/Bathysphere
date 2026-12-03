# SPDX-License-Identifier: MIT
"""A synthetic backend for the bridge's tests (api_version 1): lifecycle hooks that record what ran, a
few methods, and `run`, which runs the code a test sends."""
import asyncio
import inspect
import os

import decky
from fixture_module import VALUE  # from py_modules

if os.environ.get("IMPORT_FETCH"):  # a broker call while the bridge imports the plugin
    import urllib.request

    FETCHED = urllib.request.urlopen(os.environ["IMPORT_FETCH"]).read().decode()


def record(event):
    with open(os.path.join(decky.DECKY_PLUGIN_RUNTIME_DIR, "events"), "a") as f:
        f.write(event + "\n")


class Plugin:
    value = VALUE

    async def _migration(self):
        await asyncio.sleep(float(os.environ.get("MIGRATION_SLEEP", 0)))
        record("migration")

    async def _main(self):
        self.go = asyncio.Event()
        record("main")
        await self.go.wait()
        record("main-done")

    async def _unload(self):
        record("unload")
        await asyncio.sleep(float(os.environ.get("UNLOAD_SLEEP", 0)))
        record("unloaded")

    async def _uninstall(self):
        record("uninstall")
        await asyncio.sleep(float(os.environ.get("UNINSTALL_SLEEP", 0)))
        record("uninstalled")

    async def finish_main(self):
        self.go.set()

    async def add(self, a, b=0):
        return a + b

    def echo(self, *args, **kwargs):
        return [args, kwargs]

    async def fail(self):
        raise ValueError("bad thing")

    async def run(self, src):
        scope = {}
        exec(src, scope)
        res = scope["test"](self)
        return await res if inspect.isawaitable(res) else res
