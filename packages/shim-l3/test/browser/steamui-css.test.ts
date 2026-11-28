// SPDX-License-Identifier: GPL-2.0-or-later
// The runtime's stylesheet reader (resolver.selectorClasses, through CSSOM) on Steam's real
// stylesheets: every CSS file of the newest webpack and Vite builds the packs were verified on,
// from a SteamTracking clone (BATHYS_STEAMTRACKING; skipped without it), adopted as constructed
// stylesheets in a blank page with every network request refused. The CSS is data; no Steam
// script is loaded. Each pack's global and CSS-module classes must come out of the selectors, as
// they do on a client's page (README: cssModule/global resolve against the page's stylesheets).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { validatePack, type Pack } from "../../src/pack";
import { steamui } from "../steamtracking";

const playwright = require("playwright") as typeof import("playwright");
const PKG = join(dirname(fileURLToPath(import.meta.url)), "..");
const PROBE = readFileSync(join(PKG, ".test-out/probe.js"), "utf8");
const pack = (era: string): Pack => validatePack(JSON.parse(readFileSync(join(PKG, `anchors/${era}.json`), "utf8")));

for (const era of ["webpack", "vite"] as const) {
  test(`${era}: the pack's stylesheet classes come out of the real build's CSS through CSSOM`, async (t) => {
    const p = pack(era);
    const rev = p.verified?.[p.verified.length - 1]?.commit ?? "";
    const files = steamui(rev);
    if (!files) {
      t.skip(`set BATHYS_STEAMTRACKING to a SteamTracking clone holding ${rev}`);
      return;
    }
    const css = [...files].filter(([f]) => f.endsWith(".css")).map(([, text]) => text);
    assert.ok(css.length > 5);
    const browser = await playwright.chromium.launch();
    try {
      const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
      let requests = 0;
      await ctx.route("**/*", (r) => {
        requests++;
        return r.abort();
      });
      const page = await ctx.newPage();
      await page.setContent("<!doctype html><title>css</title>");
      await page.addScriptTag({ content: PROBE });
      const failed = await page.evaluate((texts) => {
        let bad = 0;
        const sheets: CSSStyleSheet[] = [];
        for (const text of texts as string[]) {
          const s = new CSSStyleSheet();
          try {
            s.replaceSync(text);
          } catch {
            bad++;
          }
          sheets.push(s);
        }
        document.adoptedStyleSheets = sheets;
        return bad;
      }, css);
      assert.equal(failed, 0, "every stylesheet parses");
      const classes = new Set(await page.evaluate<string[]>("window.__probe.selectorClasses()"));
      const want = p.lookups.flatMap((lk) => (lk.kind === "cssClass" && lk.find.via !== "classMap" ? [[lk.id, lk.find.via === "cssModule" ? lk.find.value : lk.find.name] as const] : []));
      assert.ok(want.length >= 4);
      for (const [id, cls] of want) assert.ok(classes.has(cls), `${era} ${id}: .${cls}`);
      assert.equal(requests, 0, "no request left the page");
      t.diagnostic(`${era}: ${css.length} stylesheets, ${classes.size} selector classes; ${want.map(([id, c]) => `${id}=.${c}`).join(" ")}`);
      await ctx.close();
    } finally {
      await browser.close();
    }
  });
}
