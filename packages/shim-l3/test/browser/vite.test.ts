// SPDX-License-Identifier: GPL-2.0-or-later
// shim-l3 on a Vite-era page: the fake Steam app (fake/steam.ts with window.__fakeEra = "vite": no
// webpack registry) and real ES module chunks served from the page's origin, shaped like Steam's
// Vite build: an entry (library.js) with static imports and a __vite__mapDeps list naming a lazy
// chunk, a React chunk exporting rolldown-style CommonJS wrappers (`__commonJSMin`), a UI chunk
// whose text holds the components' code and whose exports are the components (the Quick Access
// renderer is not exported, as in Steam's build), and a lazy chunk that must never run.
// Covered: bundler detection, chunk discovery (module script, modulepreload, resource timing,
// static imports), import() of loaded chunks only, React through the CommonJS wrappers, the
// unexported renderer met in the live page (the shipped Vite pack gives it live reach, so nothing is
// degraded), CSS-module classes, the three points working on top of it, and the Quick Access
// renderer found from its tab panels when another loader's wrapper hides its marker.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { after, before, test } from "node:test";
import { fileURLToPath } from "node:url";
import type { Browser, BrowserContext, Page } from "playwright";
import { Hostd } from "./hostd";
import { testPack } from "./packs";

const playwright = require("playwright") as typeof import("playwright");
const PKG = join(dirname(fileURLToPath(import.meta.url)), "..");
const FAKE = readFileSync(join(PKG, ".test-out/fake-steam.js"), "utf8");
const ORIGIN = "https://steamloopback.host";
const CLSTAMP = "11272995";
const PLUGIN = "io.github.alice.notes";
const QAM_KEY = "bathysphere-l3";
const MOUNTS = {
  points: [
    { plugin: PLUGIN, pluginName: "Notes", point: "gamePage", id: "notes", title: "Notes" },
    { plugin: PLUGIN, pluginName: "Notes", point: "quickAccessTab", id: "qam", title: "Notes tab" },
    { plugin: PLUGIN, pluginName: "Notes", point: "contextMenu", id: "pin", title: "Pin note" },
  ],
};

const CSS = `
body { margin: 0; font: 16px sans-serif; background: #0e141b; color: #dfe3e6; }
.GamepadMode .DialogButton { background: #3d4450; color: #fff; }
.BasicUI .gpfocus { outline: 2px solid #fff; }
.page-scroll { height: 800px; width: 860px; overflow: auto; }
.FxbXgQP6ze4- { padding: 12px; }
.hKFZHHtKR24- { min-height: 40px; }
.header { height: 160px; background: #1b2838; display: flex; align-items: flex-end; padding: 12px; }
.play-row { display: flex; gap: 12px; }
.play, .gear, .tab, .item, .qam-tab { padding: 10px 16px; background: #2a475e; border-radius: 4px; }
.tabs { display: flex; gap: 8px; margin: 12px 0; }
.z-7owsLBLxU- { position: fixed; top: 0; right: 0; width: 400px; height: 800px; background: #23262e; overflow: auto; }
.menu-layer { position: fixed; left: 200px; top: 200px; background: #3d4450; padding: 8px; z-index: 50; }
.fake-modal-layer { position: fixed; inset: 0; background: rgba(0,0,0,.6); z-index: 80; }
.DialogBody, .DialogBodyText, .DialogFooter, .DialogSubHeader, .DialogControlsSection, .DialogControlsSectionHeader { display: block; }
`;

const HTML = `<!doctype html><html><head><title>SharedJSContext</title><meta charset="utf-8">
<script>var CLSTAMP="${CLSTAMP}"; window.__fakeEra = "vite";</script><style>${CSS}</style>
<link rel="modulepreload" href="/chunk~react.js?contenthash=R">
<script type="module" src="/library.js?contenthash=L"></script>
</head><body><div id="root"></div><script src="/fake-steam.js"></script></body></html>`;

/** The chunks, keyed by path. The UI chunk holds the page bundle as dead code (its text carries the markers). */
const CHUNKS: Record<string, string> = {
  "/library.js": `const __vite__mapDeps = (i, m = __vite__mapDeps, d = m.f || (m.f = ["./chunk~lazy.js?contenthash=Z", "./css/chunk~lazy.css?contenthash=Q"])) => i.map((i) => d[i]);
import { a as require_react } from "./chunk~react.js?contenthash=R";
import "./chunk~ui.js?contenthash=U";
window.__fakeViteEntry = typeof require_react;
export const openLazy = () => import("./chunk~lazy.js?contenthash=Z");
`,
  "/chunk~react.js": `const V = window.__fakeVite.req;
if (0) void [V.createElement, V.useState, V.useEffect, V.forwardRef, V.memo, V.__CLIENT_INTERNALS_DO_NOT_USE_OR_WARN_USERS_THEY_CANNOT_UPGRADE, V.createPortal, V.flushSync, V.__DOM_INTERNALS_DO_NOT_USE_OR_WARN_USERS_THEY_CANNOT_UPGRADE, V.createRoot, V.hydrateRoot];
const __commonJSMin = (e, t) => () => (t || (e((t = { exports: {} }).exports, t, t.exports), (e = null)), t.exports);
var require_react = __commonJSMin((t, n) => { n.exports = V("17000"); });
var require_react_dom = __commonJSMin((t, n) => { n.exports = V("17001"); });
var require_client = __commonJSMin((t, n) => { n.exports = V("17002"); });
export { require_react as a, require_react_dom as b, require_client as c };
`,
  "/chunk~ui.js": `if (0) {
${FAKE}
}
const R = window.__fakeVite.req;
const focusable = R("20001").M, dialogButton = R("20002").En, modalRoot = R("20003").Dt, showModal = R("20004").Sr, textField = R("20005").vn, embedded = R("30001").pZ, menuItem = R("40002").c, menu = R("40002").o, appMenu = R("40002").menu, showContextMenu = R("40003").n;
const E = R("60001");
export { focusable as M, dialogButton as En, modalRoot as Dt, showModal as Sr, textField as vn, embedded as pZ, menuItem as c, menu as o, appMenu as am, showContextMenu as n };
export const pos = E.pos, fld = E.fld, tgl = E.tgl, tgf = E.tgf, chk = E.chk, dd = E.dd, ddi = E.ddi, pri = E.pri, hdr = E.hdr, cm = E.cm;
`,
  "/chunk~lazy.js": `window.__fakeLazyRan = true;\nexport const lazyThing = 1;\n`,
};

let browser: Browser;
let context: BrowserContext;
let page: Page;
let host: Hostd;
const pageErrors: string[] = [];
const requested: string[] = [];

before(async () => {
  browser = await playwright.chromium.launch();
  context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  page = await context.newPage();
  page.on("pageerror", (e) => pageErrors.push(String(e)));
  await page.route(`${ORIGIN}/**`, (route) => {
    const u = new URL(route.request().url());
    requested.push(u.pathname + u.search);
    if (u.pathname === "/fake-steam.js") return route.fulfill({ body: FAKE, headers: { "content-type": "text/javascript" } });
    const chunk = CHUNKS[u.pathname];
    if (chunk !== undefined) return route.fulfill({ body: chunk, headers: { "content-type": "text/javascript" } });
    if (u.pathname.endsWith(".css")) return route.fulfill({ status: 404, body: "" });
    return route.fulfill({ body: HTML, headers: { "content-type": "text/html" } });
  });
  await page.goto(`${ORIGIN}/routes/library/home`);
  host = new Hostd(await context.newCDPSession(page));
  await host.until(() => host.value<boolean>(`!!window.__fake && window.__fakeViteEntry === "function"`), "the fake Vite page");
  assert.equal(await host.value<boolean>(`"webpackChunksteamui" in window`), false, "no webpack registry on this page");
  await host.injectShim();
  await host.until(() => host.ops("hello").length > 0, "hello");
  const status = await host.injectL3({ clstamp: CLSTAMP, bundler: "vite", pack: testPack("vite") });
  assert.match(status, /started/);
  await host.push("l3.mounts", MOUNTS);
});

after(async () => {
  await browser?.close();
});

test("vite: the resolver resolves the pack over the page's chunks; the unexported renderer has live reach, so nothing is degraded", async () => {
  const res = await host.until(() => host.lastHealth("resolver"), "resolver health");
  assert.equal(res["ok"], true, JSON.stringify(res));
  assert.equal(res["reason"], undefined, "the shipped Vite pack resolves without a degraded note");
  for (const p of ["gamePage", "quickAccessTab", "contextMenu", "media"]) {
    // Quick Access health comes once the menu has drawn our tab: the menu is opened until it has
    const h = await host.until(async () => (p === "quickAccessTab" && (await host.fake("qam(true)")), host.lastHealth(p)), `${p} health`);
    assert.equal(h["ok"], true, `${p}: ${JSON.stringify(h)}`);
  }
  // the lazy chunk was read as text (to scan it) but never imported, so it never ran
  assert.equal(await host.value<unknown>("window.__fakeLazyRan === undefined"), true);
  assert.ok(requested.some((r) => r.startsWith("/chunk~lazy.js")), "its text was fetched for the scan");
  // the page's classic script (in Resource Timing, but no chunk of the module graph) was not
  // imported as a module: it ran once
  assert.equal(await host.value<number>("window.__fakeRuns"), 1);
  assert.equal(requested.filter((r) => r === "/fake-steam.js").length, 1);
  assert.deepEqual(pageErrors, []);
});

test("vite: the game-page slot, the Quick Access tab and the context menu work on the Vite page", async () => {
  await host.fake(`navigate("/routes/library/app/570")`);
  const open = await host.until(() => host.ops("surface.open").find((m) => m.p["surface"] === "gamePageSection"), "surface.open");
  assert.deepEqual(open.p, { plugin: PLUGIN, surface: "gamePageSection", id: "notes", ctx: { appid: 570 } });
  const next = await host.value<string>(`document.querySelector("[data-bathysphere-l3-gamepage]").nextElementSibling.className`);
  assert.match(next, /hKFZHHtKR24-/, "before the anchor found through the CSS-module class");
  await host.until(() => host.value<boolean>(`document.querySelector("[data-bathysphere-l3-gamepage]").textContent.includes("Section notes for 570")`), "the tree");
  assert.equal(await host.fake(`focusLabel("play")`), true);
  await host.fake(`press("DOWN")`);
  assert.equal(await host.fake("activeIsSlot()"), true, `Down from Play enters the slot; log: ${(await host.fake<string[]>("log()")).join(" | ")}`);

  // Quick Access: found on the live page (the renderer is not exported), wrapped chain-safely
  await host.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  const entry = `bathysphere:${QAM_KEY}:${PLUGIN}:qam`;
  await host.until(() => host.value<boolean>(`!!document.querySelector('[data-label="${entry}"]')`), "the plugin in the Bathysphere tab");
  assert.equal(await host.fake(`focusLabel(${JSON.stringify(entry)})`), true);
  await host.fake(`press("A")`);
  await host.until(() => host.ops("surface.open").find((m) => m.p["surface"] === "quickAccessTab"), "qam surface.open");
  await host.until(() => host.value<boolean>(`document.querySelector(".qam-panel")?.textContent.includes("Section qam") ?? false`), "the tab's tree");
  await host.fake("qam(false)");

  await host.fake("set({ menuFor: 570 })");
  await host.until(() => host.value<boolean>(`!!document.querySelector('[data-label="menu:Pin note"]')`), "our entry");
  assert.equal(await host.fake(`selectMenu("Pin note")`), true);
  const run = await host.until(() => host.ops("menu.run")[0], "menu.run");
  assert.deepEqual(run.p, { plugin: PLUGIN, id: "pin", ctx: { appid: 570 } });
  assert.deepEqual(pageErrors, []);
});

test("vite: where Steam's DialogButton is met only in the live page, the Bathysphere list draws its entries as Focusables", async () => {
  // the UI chunk no longer exports the button: the resolver defers it to the live page (no value)
  const ui = CHUNKS["/chunk~ui.js"]!.replace(", dialogButton = R(\"20002\").En", "").replace(", dialogButton as En", "");
  assert.notEqual(ui, CHUNKS["/chunk~ui.js"]);
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  const p = await ctx.newPage();
  const errors: string[] = [];
  p.on("pageerror", (e) => errors.push(String(e)));
  await p.route(`${ORIGIN}/**`, (route) => {
    const u = new URL(route.request().url());
    if (u.pathname === "/fake-steam.js") return route.fulfill({ body: FAKE, headers: { "content-type": "text/javascript" } });
    const chunk = u.pathname === "/chunk~ui.js" ? ui : CHUNKS[u.pathname];
    if (chunk !== undefined) return route.fulfill({ body: chunk, headers: { "content-type": "text/javascript" } });
    if (u.pathname.endsWith(".css")) return route.fulfill({ status: 404, body: "" });
    return route.fulfill({ body: HTML, headers: { "content-type": "text/html" } });
  });
  await p.goto(`${ORIGIN}/routes/library/home`);
  const h = new Hostd(await ctx.newCDPSession(p));
  await h.until(() => h.value<boolean>(`!!window.__fake && window.__fakeViteEntry === "function"`), "the fake Vite page");
  await h.injectShim();
  await h.until(() => h.ops("hello").length > 0, "hello");
  assert.match(await h.injectL3({ clstamp: CLSTAMP, bundler: "vite", pack: testPack("vite") }), /started/);
  await h.push("l3.mounts", MOUNTS);
  assert.match(String((await h.until(() => h.lastHealth("resolver"), "resolver health"))["reason"]), /renderer\.dialogButton/);
  await h.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  const entry = `bathysphere:${QAM_KEY}:${PLUGIN}:qam`;
  await h.until(() => h.value<boolean>(`!!document.querySelector('[data-label="${entry}"]')`), "the entry, drawn");
  assert.equal(await h.fake(`focusLabel(${JSON.stringify(entry)})`), true);
  await h.fake(`press("A")`);
  await h.until(() => h.ops("surface.open").find((m) => m.p["surface"] === "quickAccessTab"), "A on it opens the plugin");
  assert.deepEqual(errors, []);
  await ctx.close();
});

test("vite: another loader's wrapper on the renderer before shim-l3 hides its marker; found from the tab panels, both tabs show", async () => {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  const p = await ctx.newPage();
  const errors: string[] = [];
  p.on("pageerror", (e) => errors.push(String(e)));
  await p.route(`${ORIGIN}/**`, (route) => {
    const u = new URL(route.request().url());
    if (u.pathname === "/fake-steam.js") return route.fulfill({ body: FAKE, headers: { "content-type": "text/javascript" } });
    const chunk = CHUNKS[u.pathname];
    if (chunk !== undefined) return route.fulfill({ body: chunk, headers: { "content-type": "text/javascript" } });
    if (u.pathname.endsWith(".css")) return route.fulfill({ status: 404, body: "" });
    return route.fulfill({ body: HTML, headers: { "content-type": "text/html" } });
  });
  await p.goto(`${ORIGIN}/routes/library/home`);
  const h = new Hostd(await ctx.newCDPSession(p));
  await h.until(() => h.value<boolean>(`!!window.__fake && window.__fakeViteEntry === "function"`), "the fake Vite page");
  await h.fake("otherLoader()");
  await h.injectShim();
  await h.until(() => h.ops("hello").length > 0, "hello");
  assert.match(await h.injectL3({ clstamp: CLSTAMP, bundler: "vite", pack: testPack("vite") }), /started/);
  await h.push("l3.mounts", MOUNTS);
  const qh = await h.until(async () => (await h.fake("qam(true)"), h.lastHealth("quickAccessTab")), "qam health");
  assert.equal(qh["ok"], true, JSON.stringify(qh));
  assert.match(String(qh["reason"]), /found from its tab panels/);
  await h.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  const entry = `bathysphere:${QAM_KEY}:${PLUGIN}:qam`;
  await h.until(() => h.value<boolean>(`!!document.querySelector('[data-label="${entry}"]')`), "the plugin in the Bathysphere tab");
  assert.deepEqual(await h.value<string[]>(`[...document.querySelectorAll(".qam-tab")].map((t) => t.dataset.label)`), ["qamtab:notifications", "qamtab:settings", "qamtab:999", `qamtab:${QAM_KEY}`]);
  assert.equal(await h.fake(`focusLabel(${JSON.stringify(entry)})`), true);
  await h.fake(`press("A")`);
  await h.until(() => h.value<boolean>(`document.querySelector(".qam-panel")?.textContent.includes("Section qam") ?? false`), "our plugin's panel");
  assert.deepEqual(errors, []);
  await ctx.close();
});
