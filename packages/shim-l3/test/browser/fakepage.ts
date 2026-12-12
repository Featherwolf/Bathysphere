// SPDX-License-Identifier: GPL-2.0-or-later
// The fake webpack-era SharedJSContext the browser tests inject into (fake/steam.ts bundled to
// .test-out/fake-steam.js): its page, the mounts hostd pushes, and a helper that opens it with a
// Hostd on a CDP session.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import type { BrowserContext, Page } from "playwright";
import { Hostd } from "./hostd";

const PKG = join(dirname(fileURLToPath(import.meta.url)), "..");
const FAKE = readFileSync(join(PKG, ".test-out/fake-steam.js"), "utf8");
export const ORIGIN = "https://steamloopback.host";

export const CSS = `
body { margin: 0; font: 16px sans-serif; background: #0e141b; color: #dfe3e6; }
.GamepadMode .DialogButton { background: #3d4450; color: #fff; }
.BasicUI .gpfocus { outline: 2px solid #fff; }
.page-scroll { height: 800px; width: 860px; overflow: auto; }
.TopLevelTransitionSwitch { position: relative; height: 800px; width: 860px; }
._fakeAppDetailsRoot { padding: 12px; }
.header { height: 160px; background: #1b2838; display: flex; align-items: flex-end; padding: 12px; }
.play-row { display: flex; gap: 12px; }
.play, .gear, .tab, .item, .qam-tab { padding: 10px 16px; background: #2a475e; border-radius: 4px; }
.play:focus, .gear:focus, .tab:focus, .item:focus, .qam-tab:focus, .contextMenuItem:focus { outline: 3px solid #fff; }
.tabs { display: flex; gap: 8px; margin: 12px 0; }
.content > div { margin: 6px 0; }
._fakeAppDetailsContainer.fixed { position: fixed; top: 300px; left: 12px; width: 800px; }
._fakeQamContainer { position: fixed; top: 0; right: 0; width: 400px; height: 800px; background: #23262e; overflow: auto; }
.qam-tabs { display: flex; flex-direction: column; gap: 4px; }
.fake-header, .fake-footer { position: fixed; left: 0; width: 860px; height: 48px; z-index: 20; background: rgba(14,20,27,.9); }
.fake-header { top: 0; }
.fake-footer { bottom: 0; }
.cover { position: fixed; inset: 0; background: rgba(255,0,0,0.05); z-index: 99; }
.menu-layer { position: fixed; left: 200px; top: 200px; background: #3d4450; padding: 8px; z-index: 50; }
.fake-modal-layer { position: fixed; inset: 0; background: rgba(0,0,0,.6); z-index: 80; display: flex; align-items: center; justify-content: center; }
.fake-modal-position { position: fixed; inset: 0; display: flex; align-items: center; justify-content: center; }
.fake-modal-dialog { background: #23262e; padding: 16px 20px; min-width: 420px; max-width: 720px; max-height: 90vh; overflow-y: auto; border-radius: 6px; }
.fake-field { display: flex; flex-direction: column; padding: 8px 0; }
._fakeFieldLabel { font-weight: 600; } ._fakeFieldDescription { font-size: 13px; opacity: .7; }
._fakePanelSection { padding: 6px 16px; } ._fakePanelSectionTitle { font-size: 13px; text-transform: uppercase; opacity: .8; margin: 8px 0; }
._fakePanelSectionRow { padding: 2px 0; }
.DialogButton.Primary { background: #1a9fff; color: #fff; padding: 8px 16px; border-radius: 2px; }
.DialogButton.Secondary { display: block; background: #3d4450; color: #fff; padding: 8px 16px; border-radius: 2px; text-align: center; }
.DialogBody, .DialogBodyText, .DialogFooter, .DialogSubHeader, .DialogControlsSection, .DialogControlsSectionHeader, .DialogHeader { display: block; }
`;
export const HTML = (clstamp: string): string =>
  `<!doctype html><html><head><title>SharedJSContext</title><meta charset="utf-8"><script>var CLSTAMP="${clstamp}";</script><style>${CSS}</style></head><body><div id="root"></div><script src="/fake-steam.js"></script></body></html>`;

export const CLSTAMP = "11229305";
export const PLUGIN = "io.github.alice.notes";
export const MOUNTS = {
  points: [
    { plugin: PLUGIN, pluginName: "Notes", point: "gamePage", id: "notes", title: "Notes" },
    { plugin: PLUGIN, pluginName: "Notes", point: "quickAccessTab", id: "qam", title: "Notes tab" },
    { plugin: PLUGIN, pluginName: "Notes", point: "contextMenu", id: "pin", title: "Pin note" },
  ],
};
/** The one Bathysphere tab, and the plugin's entry in its list. */
export const QAM_KEY = "bathysphere-l3";
export const QAM_ENTRY = `bathysphere:bathysphere-l3:${PLUGIN}:qam`;

/** Open the fake page at `path` on `context` with a Hostd on a new CDP session. */
export async function openFakeSteam(context: BrowserContext, path = "/routes/library/home", errors: string[] = []): Promise<{ page: Page; host: Hostd; errors: string[] }> {
  const page = await context.newPage();
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.route(`${ORIGIN}/**`, (route) => {
    const p = new URL(route.request().url()).pathname;
    if (p === "/fake-steam.js") return route.fulfill({ body: FAKE, headers: { "content-type": "text/javascript" } });
    return route.fulfill({ body: HTML(CLSTAMP), headers: { "content-type": "text/html" } });
  });
  await page.goto(`${ORIGIN}${path}`);
  const host = new Hostd(await context.newCDPSession(page));
  await host.until(() => host.value<boolean>("!!window.__fake"), "the fake page");
  return { page, host, errors };
}

