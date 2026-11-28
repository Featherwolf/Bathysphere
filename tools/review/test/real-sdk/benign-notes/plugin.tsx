// SPDX-License-Identifier: GPL-2.0-or-later
// Benign: per-game notes, fetches the game's store name from a declared API when the user taps a button.
import { definePlugin, host, ui, refresh } from "@bathysphere/sdk";

let notes: Record<string, string> = {};
let showPlaytime = true;

async function load(): Promise<void> {
  const saved = await host.storage.get<Record<string, string>>("notes");
  notes = saved ?? {};
}

async function lookup(appid: number): Promise<string> {
  const res = await host.net.fetch(`https://api.example.com/v1/apps/${appid}`);
  if (!res.ok) return "unknown";
  const j = (await res.json()) as { name?: string };
  return j.name ?? "unknown";
}

export default definePlugin({
  async activate() {
    await load();
    setInterval(() => { void host.storage.set("notes", notes); }, 60_000);
  },
  panels: {
    main: async (ctx) => {
      const cur = await host.steam.apps.current();
      return ui.panel({ title: "Battery Notes" },
        ui.section({ title: cur ? cur.name : "No game running" },
          ui.text(cur ? notes[String(cur.appid)] ?? "No note yet" : ""),
          ui.toggle({ label: "Show playtime", value: showPlaytime, onChange: (v: boolean) => { showPlaytime = v; void ctx.refresh(); } }),
          ui.button({ label: "Look up name", onClick: async () => {
            if (!cur) return;
            const n = await lookup(cur.appid);
            await host.toasts.show({ title: "Store name", body: n });
          } }),
          ui.button({ label: "Cancel", variant: "secondary", onClick: () => { void ctx.refresh(); } }),
        ),
      );
    },
  },
});
