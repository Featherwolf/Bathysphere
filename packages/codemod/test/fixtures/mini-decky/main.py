# SPDX-License-Identifier: MIT
import os
import subprocess
import decky
from helper import power

class Plugin:
    async def get_setting(self, key, default):
        return self.settings.getSetting(key, default)

    async def set_setting(self, key, value):
        self.settings.setSetting(key, value)

    async def scale(self, value: int,
                    factor: int) -> int:
        return value * factor

    async def set_tdp(self, watts):
        return power.write(watts)

    async def restart_service(self):
        subprocess.run(["systemctl", "restart", "foo.service"])

    async def fetch_news(self):
        import urllib.request
        return urllib.request.urlopen("https://news.example.org/feed").read()

    async def _main(self):
        decky.emit("tick", 1)

    async def _unload(self):
        pass
