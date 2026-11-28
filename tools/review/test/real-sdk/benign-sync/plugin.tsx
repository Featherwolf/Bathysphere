// SPDX-License-Identifier: GPL-2.0-or-later
// Benign: syncs notes to the author's own server with a token the user enters; README discloses it.
import { definePlugin, host, ui } from "@bathysphere/sdk";
const API = "https://notes.example.org/v1";
let status = "";
async function token(): Promise<string | null> { return host.secrets.get("token"); }
async function sync(): Promise<void> {
  const t = await token();
  if (!t) { status = "No token"; return; }
  const notes = await host.fs.read("notes.txt");
  const res = await host.net.fetch(`${API}/notes`, { method: "PUT", headers: { authorization: `Bearer ${t}` }, body: notes });
  status = res.ok ? "Synced" : `Error ${res.status}`;
}
export default definePlugin({
  commands: { sync: async () => { await sync(); } },
  panels: {
    main: (ctx) => ui.panel({ title: "Notes Sync" },
      ui.textField({ label: "Sync token", value: "", secret: true, onSubmit: async (v: string) => { await host.secrets.set("token", v); await ctx.refresh(); } }),
      ui.button({ label: "Sync now", onClick: async () => { await sync(); await ctx.refresh(); } }),
      ui.text(status),
    ),
  },
});
