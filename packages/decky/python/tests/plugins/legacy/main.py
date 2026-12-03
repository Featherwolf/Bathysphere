# SPDX-License-Identifier: MIT
"""A synthetic backend for the bridge's tests with api_version 0 or none: `self` is the class itself."""


class Plugin:
    main_self = None

    async def _main(self):
        Plugin.main_self = self

    async def who(self, greeting="hi"):
        return [greeting, self is Plugin, self.main_self is Plugin]
