// SPDX-License-Identifier: GPL-2.0-or-later
// shim-l3's paint budget (SPEC §6.8 rule 15) on the checked trees, in Chromium: an estimate, since Steam's components
// are drawn as plain boxes and Steam's own CSS is not there.
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import type { Finding } from "./scan";

export async function paint(trees: { name: string; tree: unknown; width: number }[], sheets: string[], plugin: string): Promise<Finding[] | string> {
  let chromium;
  try {
    chromium = createRequire(import.meta.url)("playwright").chromium;
  } catch {
    return 'not measured: no Playwright (npm install -g playwright, npx playwright install chromium, NODE_PATH="$(npm root -g)")';
  }
  const exe = process.env["BATHYS_CHROMIUM"];
  const browser = await chromium.launch(exe ? { executablePath: exe } : {}).catch(() => undefined);
  if (!browser) return "not measured: Chromium did not start (set BATHYS_CHROMIUM to its path)";
  try {
    const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
    await page.setContent("<!doctype html><html><head></head><body></body></html>");
    await page.addScriptTag({ content: readFileSync(new URL("page.js", import.meta.url), "utf8") });
    const out: Finding[] = [];
    for (const t of trees) {
      const drops: { kind: string; n: number }[] = await page.evaluate(([tree, s, p, w]: [unknown, string[], string, number]) => (window as any).__draw(tree, s, p, w), [t.tree, sheets, plugin, t.width]);
      for (const d of drops) out.push({ what: t.name, why: `${d.kind}: ${d.n} turned off` });
    }
    return out;
  } finally {
    await browser.close();
  }
}
