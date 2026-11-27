// SPDX-License-Identifier: GPL-2.0-or-later
// Benign: greets the user by persona and searches a game database; one helper formats both strings.
import { definePlugin, host, ui } from "@bathysphere/sdk";
const clean = (s: string): string => s.trim().slice(0, 64);
let results: string[] = [];
class Search {
  private last = "";
  async run(q: string): Promise<void> {
    this.last = clean(q);
    const r = await host.net.fetch("https://db.example.com/search?q=" + encodeURIComponent(this.last));
    results = r.ok ? ((await r.json()) as string[]) : [];
  }
}
const search = new Search();
export default definePlugin({
  panels: {
    main: async (ctx) => {
      const me = await host.steam.user.current();
      return ui.panel({ title: "Game Finder" },
        ui.text(me ? `Hi ${clean(me.persona)}` : "Hi"),
        ui.textField({ label: "Search", value: "", onSubmit: async (v: string) => { await search.run(v); await ctx.refresh(); } }),
        ui.list(...results.map((x) => ui.listItem({ label: clean(x) }))),
      );
    },
  },
});
