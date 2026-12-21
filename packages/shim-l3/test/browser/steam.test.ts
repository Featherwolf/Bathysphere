// SPDX-License-Identifier: GPL-2.0-or-later
// shim-l3 in Chromium on a fake webpack-era SharedJSContext page (fake/steam.ts: real React
// 19.1.1, a webpack module registry, a Steam-like focus tree), injected over CDP after the real
// L2 shim exactly as hostd does. Covered: the resolver against the page's module registry, the
// l3.health of every point, the game-page slot (placement before the anchor, placeholder, surface
// open/close, appid in ctx), focus handoff into and out of the slot with Steam-style nav, A on a
// button (ui.event), the Steam TextField modal for text fields, secret fields as host lines, a
// page rebuild (reattach within the grace, root still mounted, no new surface.open), early-press
// replay, the self-tests that fail (no anchor, appid mismatch, a covered slot, more than three
// failed reattaches in 30 s), the Quick Access tab (chain-safe wrapper, open/close with the
// selected tab, restore on teardown, beside another loader's wrapper put on before or after ours)
// and the library context menu (entry, menu.run).
import assert from "node:assert/strict";
import { dirname, join } from "node:path";
import { after, before, test } from "node:test";
import { fileURLToPath } from "node:url";
import type { Browser, BrowserContext, Page } from "playwright";
import type { Lookup, Pack } from "../../src/pack";
import { CLSTAMP, MOUNTS, openFakeSteam, PLUGIN, QAM_ENTRY, QAM_KEY } from "./fakepage";
import { Hostd } from "./hostd";
import { packWithout, shippedPack, testPack } from "./packs";

const playwright = require("playwright") as typeof import("playwright");
const PKG = join(dirname(fileURLToPath(import.meta.url)), "..");
const SHOTS = join(PKG, ".test-out");

let browser: Browser;
let context: BrowserContext;
let page: Page;
let host: Hostd;
const pageErrors: string[] = [];

async function freshPage(path = "/routes/library/home"): Promise<void> {
  // one page at a time: earlier pages' timers would only add load
  await page?.close().catch(() => undefined);
  const o = await openFakeSteam(context, path, pageErrors);
  page = o.page;
  host = o.host;
}

async function start(pack: unknown = testPack("webpack")): Promise<void> {
  await host.injectShim();
  await host.until(() => host.ops("hello").length > 0, "hello");
  const status = await host.injectL3({ clstamp: CLSTAMP, bundler: "webpack", pack });
  assert.match(status, /started/);
  await host.push("l3.mounts", MOUNTS);
}

/** Quick Access health comes once the menu has drawn our tab: open the menu until it has. */
const qamHealth = (): Promise<Record<string, unknown>> => host.until(async () => (await host.fake("qam(true)"), host.lastHealth("quickAccessTab")), "qam health");

before(async () => {
  browser = await playwright.chromium.launch();
  context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
});

after(async () => {
  await browser?.close();
});

test("the resolver resolves the pack on the webpack registry and every point reports healthy", async () => {
  await freshPage();
  await start();
  const res = await host.until(() => host.lastHealth("resolver"), "resolver health");
  assert.equal(res["ok"], true, JSON.stringify(res));
  for (const p of ["gamePage", "quickAccessTab", "contextMenu", "media", "route", "homeSuggestion"]) {
    const h = p === "quickAccessTab" ? await qamHealth() : await host.until(() => host.lastHealth(p), `${p} health`);
    assert.equal(h["ok"], true, `${p}: ${JSON.stringify(h)}`);
  }
  // nothing of shim-l3 on window, the probe chunk was taken out of webpackChunksteamui again
  assert.equal(await host.value<number>("window.webpackChunksteamui.length"), 0);
  assert.deepEqual(pageErrors, []);
});

test("the shipped packs have core.reactDomClient in the game-page point", () => {
  for (const era of ["webpack", "vite"] as const) {
    const p = shippedPack(era) as { lookups: { id: string }[]; points: Record<string, { lookups: string[] }> };
    assert.ok(p.lookups.some((l) => l.id === "core.reactDomClient"), era);
    assert.ok(p.points["gamePageSection"]!.lookups.includes("core.reactDomClient"), era);
  }
});

test("a pack without core.reactDomClient pauses only the game page, with the reason", async () => {
  await freshPage();
  await start(packWithout("webpack", "core.reactDomClient"));
  const g = await host.until(() => host.lastHealth("gamePage"), "gamePage health");
  assert.equal(g["ok"], false);
  assert.match(String(g["reason"]), /core\.reactDomClient/);
  assert.equal((await qamHealth())["ok"], true);
  assert.equal((await host.until(() => host.lastHealth("resolver"), "resolver"))["ok"], true);
});

test("game-page slot: placed before the anchor, placeholder then tree, ctx appid, focus in and out", async () => {
  await freshPage();
  await start();
  await host.until(() => host.lastHealth("gamePage"), "gamePage health");
  await host.fake(`navigate("/routes/library/app/570")`);
  const open = await host.until(() => host.ops("surface.open")[0], "surface.open");
  assert.deepEqual(open.p, { plugin: PLUGIN, surface: "gamePageSection", id: "notes", ctx: { appid: 570 } });
  // the host container sits right before the anchor, inside the page root's element
  const place = await host.value<{ next: string; parent: string }>(`(() => {
    const h = document.querySelector("[data-bathysphere-l3-gamepage]");
    return { next: h.nextElementSibling.className, parent: h.parentElement.className };
  })()`);
  assert.match(place.next, /_fakeAppDetailsContainer/);
  assert.match(place.parent, /_fakeAppDetailsRoot/);
  await host.until(() => host.value<boolean>(`document.querySelector("[data-bathysphere-l3-gamepage]").textContent.includes("Section notes for 570")`), "the tree");
  // the secret field is a host line; the plain one is drawn
  const text = await host.value<string>(`document.querySelector("[data-bathysphere-l3-gamepage]").textContent`);
  assert.match(text, /Enter this in Bathysphere Home/);
  assert.doesNotMatch(text, /Password/);
  // Steam-style nav: Play -> slot -> tabs, and back
  assert.equal(await host.fake(`focusLabel("play")`), true);
  assert.equal(await host.fake(`press("DOWN")`), true);
  assert.equal(await host.fake("activeIsSlot()"), true, `log: ${(await host.fake<string[]>("log()")).join(" | ")}`);
  assert.equal(await host.fake("slotStop()"), "k:b1", await host.value<string>(`JSON.stringify({ f: [...document.querySelectorAll(".bs-focused")].map((e) => e.getAttribute("data-bs-stop")), attr: [...document.querySelectorAll("[data-bathysphere-l3-render]")].map((e) => e.getAttribute("data-bathysphere-l3-focused")), log: window.__fake.log() })`));
  await host.fake(`press("RIGHT")`);
  assert.equal(await host.fake("slotStop()"), "k:b2");
  await host.fake(`press("DOWN")`);
  assert.equal(await host.fake("slotStop()"), "k:t1");
  await host.fake(`press("DOWN")`);
  assert.equal(await host.fake("slotStop()"), "k:name");
  await host.fake(`press("DOWN")`);
  assert.equal(await host.fake("slotStop()"), "k:pw");
  // at the slot's bottom edge Steam's nav takes over: the tabs below
  await host.fake(`press("DOWN")`);
  assert.equal(await host.fake("focused()"), "tab:Activity");
  assert.equal(await host.fake("activeIsSlot()"), false);
  // no ghost ring in the slot while Steam's focus is elsewhere
  assert.equal(await host.fake("slotStop()"), null);
  // back up: into the slot at its last stop, then up to Play
  await host.fake(`press("UP")`);
  assert.equal(await host.fake("activeIsSlot()"), true);
  assert.equal(await host.fake("slotStop()"), "k:pw");
  for (let i = 0; i < 3; i++) await host.fake(`press("UP")`);
  assert.equal(await host.fake("slotStop()"), "k:b1");
  await host.fake(`press("UP")`);
  assert.equal(await host.fake("focused()"), "play");
  await page.screenshot({ path: join(SHOTS, "gamepage.png") });
  assert.deepEqual(pageErrors, []);
});

test("A on a button sends ui.event; A on a text field opens Steam's TextField and sends onChange", async () => {
  // continues on the page of the previous test
  await host.fake(`press("DOWN")`);
  assert.equal(await host.fake("slotStop()"), "k:b1");
  await host.fake(`press("A")`);
  const ev = await host.until(() => host.ops("ui.event")[0], "ui.event");
  assert.equal(ev.p["handler"], "h:1");
  assert.equal(ev.p["surface"], "gamePageSection");
  assert.equal(typeof ev.p["inst"], "number");
  for (let i = 0; i < 2; i++) await host.fake(`press("DOWN")`);
  assert.equal(await host.fake("slotStop()"), "k:name");
  await host.fake(`press("A")`);
  await host.until(() => host.value<boolean>(`!!document.querySelector(".fake-modal-layer .fake-text-input")`), "the TextField modal");
  await host.evaluate(`(() => {
    const i = document.querySelector(".fake-modal-layer .fake-text-input");
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
    set.call(i, "Grace");
    i.dispatchEvent(new Event("input", { bubbles: true }));
  })()`);
  await host.evaluate(`[...document.querySelectorAll(".fake-modal-layer .DialogButton")].find((b) => b.textContent === "OK").dispatchEvent(new CustomEvent("vgp_onok", { bubbles: true, cancelable: true, detail: { button: 1 } }))`);
  const change = await host.until(() => host.ops("ui.event").find((m) => m.p["handler"] === "h:4"), "onChange");
  assert.equal(change.p["value"], "Grace");
  assert.equal(await host.value<boolean>(`!!document.querySelector(".fake-modal-layer")`), false, "the modal closed");
});

test("a page rebuild: the same host goes back within the grace, still mounted, no second surface.open", async () => {
  const opens = host.ops("surface.open").length;
  const before = await host.value<string>(`document.querySelector("[data-bathysphere-l3-gamepage] [data-bathysphere-l3-render]").dataset.mark = "kept"`);
  assert.equal(before, "kept");
  for (let i = 0; i < 5; i++) {
    await host.fake("rebuild()");
    await page.waitForTimeout(60);
  }
  await host.until(() => host.value<boolean>(`document.querySelector("[data-bathysphere-l3-gamepage]")?.isConnected && document.querySelector("[data-bathysphere-l3-gamepage]").nextElementSibling?.className.includes("_fakeAppDetailsContainer")`), "reattached");
  assert.equal(await host.value<string>(`document.querySelector("[data-bathysphere-l3-gamepage] [data-bathysphere-l3-render]").dataset.mark`), "kept", "the renderer element survived");
  assert.equal(host.ops("surface.open").length, opens, "no new surface");
  // still navigable under the rebuilt page's focus node
  assert.equal(await host.fake(`focusLabel("play")`), true);
  await host.fake(`press("DOWN")`);
  assert.equal(await host.fake("activeIsSlot()"), true);
  assert.equal((await host.until(() => host.lastHealth("gamePage"), "health"))["ok"], true);
});

test("a host dialog over a §6 game-page section covers the screen, not only the section", async () => {
  await freshPage();
  await start();
  await host.until(() => host.lastHealth("gamePage"), "gamePage health");
  await host.fake(`navigate("/routes/library/app/570")`);
  await host.until(() => host.value<boolean>(`!!document.querySelector("[data-bathysphere-l3-gamepage]")?.textContent.includes("Section notes for 570")`), "the tree");
  // Steam's Chromium gives a size container layout containment, which keeps a fixed layer inside it
  await host.value(`(() => { const s = document.createElement("style"); s.textContent = ".bs-root { contain: layout; }"; document.head.append(s); return 1; })()`);
  await host.push("dialog.open", { dialogId: "d:4", plugin: PLUGIN, pluginName: "Notes", kind: "confirm", title: "Delete shader cache?", body: "Notes will delete the shader cache of 1 game.", lines: ["Portal 2: 2.5 MB"], ok: "Delete", destructive: true });
  await host.until(() => host.value<boolean>(`!!document.querySelector("[data-bathysphere-l3-gamepage] .bs-sheet")`), "the dialog");
  const box = await host.value<{ layer: number; screen: number; fits: boolean }>(`(() => {
    const s = document.querySelector(".bs-sheet");
    return { layer: document.querySelector(".bs-layer").getBoundingClientRect().height, screen: innerHeight, fits: s.scrollHeight <= s.clientHeight + 1 };
  })()`);
  assert.ok(box.layer === box.screen && box.fits, JSON.stringify(box));
  assert.deepEqual(pageErrors, []);
});

test("an openUrl sheet in Steam offers to open the page in Steam's browser, where hostd opens it", async () => {
  await freshPage();
  await start();
  await host.until(() => host.lastHealth("gamePage"), "gamePage health");
  await host.fake(`navigate("/routes/library/app/570")`);
  await host.until(() => host.value<boolean>(`!!document.querySelector("[data-bathysphere-l3-gamepage]")?.textContent.includes("Section notes for 570")`), "the tree");
  await host.push("dialog.open", { dialogId: "d:5", plugin: PLUGIN, pluginName: "Notes", kind: "openUrl", title: "Open link", url: "https://example.com/notes", domain: "example.com" });
  await host.until(() => host.value<boolean>(`!!document.querySelector(".bs-sheet")`), "the sheet");
  assert.deepEqual(await host.value<string[]>(`[...document.querySelectorAll(".bs-sheet .bs-btn")].map((b) => b.textContent.trim())`), ["Close", "Open in Steam browser"]);
  assert.deepEqual(pageErrors, []);
});

test("leaving the game page closes the surface", async () => {
  const inst = host.ops("surface.open").length;
  await host.fake(`navigate("/routes/library/home")`);
  const close = await host.until(() => host.ops("surface.close").find((m) => m.p["surface"] === "gamePageSection"), "surface.close");
  assert.equal(close.p["plugin"], PLUGIN);
  assert.equal(await host.value<boolean>(`!!document.querySelector("[data-bathysphere-l3-gamepage]")`), false);
  assert.ok(inst >= 1);
});

test("a host Copy (a Run-this-yourself step) reports copy.done before the text lands on the clipboard", async () => {
  await freshPage();
  await context.grantPermissions(["clipboard-read", "clipboard-write"], { origin: "https://steamloopback.host" });
  host.answers.set("plugin.instructions", () => [{ id: "setup", title: "Set up the helper", admin: false, steps: [{ text: "Run this", command: "echo bathysphere-copy-test" }] }]);
  host.answers.set("surface.open", () => ({ inst: 900, tree: { type: "panel", children: [{ type: "instructions", key: "i1", id: "setup" }] } }));
  await start();
  await host.until(() => host.lastHealth("gamePage"), "gamePage health");
  await host.fake(`navigate("/routes/library/app/570")`);
  await host.until(() => host.value<boolean>(`!!document.querySelector("[data-bathysphere-l3-gamepage]") && document.querySelector("[data-bathysphere-l3-gamepage]").textContent.includes("Set up the helper")`), "the instructions button");
  assert.equal(await host.fake(`focusLabel("play")`), true);
  await host.fake(`press("DOWN")`);
  assert.equal(await host.fake("activeIsSlot()"), true);
  await host.fake(`press("A")`);
  await host.until(() => host.value<boolean>(`document.body.textContent.includes("echo bathysphere-copy-test")`), "the card");
  // the card's focus starts on Close, at its foot; the step's Copy button is above it
  assert.equal(await host.fake("slotStop()"), "dialog/close");
  await host.fake(`press("UP")`);
  assert.equal(await host.fake("slotStop()"), "instructions/0/copy");
  assert.equal(host.ops("copy.done").length, 0);
  const before = host.msgs.length;
  await host.fake(`press("A")`);
  const done = await host.until(() => host.ops("copy.done")[0], "copy.done");
  assert.deepEqual(done.p, { plugin: PLUGIN });
  const order = host.msgs.slice(before).map((m) => m.op);
  assert.equal(order[0], "copy.done", order.join(","));
  await host.until(async () => (await host.value<string>(`navigator.clipboard.readText().catch(() => "")`)) === "echo bathysphere-copy-test" || undefined, "the clipboard holds the command");
  assert.deepEqual(pageErrors, []);
});

test("early press: a Down made before the slot exists is replayed into it", async () => {
  await freshPage();
  await start();
  await host.until(() => host.lastHealth("gamePage"), "gamePage health");
  // the page enters with its container not laid out yet (position: fixed: offsetParent null)
  await host.fake(`set({ anchorMode: "fixed" })`);
  await host.fake(`navigate("/routes/library/app/440")`);
  await page.waitForTimeout(80);
  assert.equal(await host.fake(`focusLabel("play")`), true);
  await host.fake(`press("DOWN")`);
  assert.equal(await host.fake("focused()"), "tab:Activity", "the slot was not there yet");
  await page.waitForTimeout(300);
  await host.fake(`set({ anchorMode: "" })`);
  await host.until(() => host.fake<boolean>("activeIsSlot()"), "the replayed press", 3000);
});

test("self-test: no anchor on a game-page route within 3 s pauses the point", async () => {
  await freshPage();
  await start();
  await host.until(() => host.lastHealth("gamePage"), "gamePage health");
  await host.fake(`set({ noAnchorProp: true })`);
  await host.fake(`navigate("/routes/library/app/10")`);
  const h = await host.until(() => (host.lastHealth("gamePage")?.["ok"] === false ? host.lastHealth("gamePage") : undefined), "gamePage failure", 6000);
  assert.match(String(h["reason"]), /no visible game-page anchor within 3 s/);
});

test("self-test: an appid mismatch between the page and the route pauses the point", async () => {
  await freshPage();
  await start();
  await host.until(() => host.lastHealth("gamePage"), "gamePage health");
  await host.fake(`set({ overviewAppid: 999 })`);
  await host.fake(`navigate("/routes/library/app/10")`);
  const h = await host.until(() => (host.lastHealth("gamePage")?.["ok"] === false ? host.lastHealth("gamePage") : undefined), "gamePage failure", 6000);
  assert.match(String(h["reason"]), /appid mismatch/);
  assert.equal(host.ops("surface.open").length, 0);
});

test("self-test: elementFromPoint at the centre of the slot's visible part must hit the slot", async () => {
  await freshPage();
  await start();
  await host.until(() => host.lastHealth("gamePage"), "gamePage health");
  await host.fake(`set({ coverSlot: true })`);
  await host.fake(`navigate("/routes/library/app/20")`);
  const h = await host.until(() => (host.lastHealth("gamePage")?.["ok"] === false ? host.lastHealth("gamePage") : undefined), "gamePage failure", 6000);
  assert.match(String(h["reason"]), /elementFromPoint .* hits div\.cover, not the slot/);
  // the failing point unmounted itself
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector("[data-bathysphere-l3-gamepage]")`)), "unmounted");
});

test("self-test: a cover gone within 3 s of the mount (Steam fading the page in) is not a failure", async () => {
  await freshPage();
  await start();
  await host.until(() => host.lastHealth("gamePage"), "gamePage health");
  await host.fake(`set({ coverSlot: true })`);
  await host.fake(`navigate("/routes/library/app/20")`);
  await host.until(() => host.value<boolean>(`!!document.querySelector("[data-bathysphere-l3-gamepage]")`), "mounted");
  await page.waitForTimeout(1000);
  await host.fake(`set({ coverSlot: false })`);
  await page.waitForTimeout(3000);
  assert.equal(host.lastHealth("gamePage")?.["ok"], true);
  assert.equal(await host.value<boolean>(`!!document.querySelector("[data-bathysphere-l3-gamepage]")`), true);
});

test("more than 3 failed reattaches in 30 s pause the point", async () => {
  await freshPage();
  await start();
  await host.until(() => host.lastHealth("gamePage"), "gamePage health");
  await host.fake(`navigate("/routes/library/app/30")`);
  await host.until(() => host.ops("surface.open").length > 0, "mounted");
  for (let i = 0; i < 4; i++) {
    const opens = host.ops("surface.open").length;
    // a rebuild whose page is not laid out for longer than the 2 s grace
    await host.fake(`set({ anchorMode: "fixed" })`);
    await host.fake("rebuild()");
    await page.waitForTimeout(2300);
    await host.fake(`set({ anchorMode: "" })`);
    if (i === 3) break;
    // a failed reattach tears the slot down and mounts it anew: let that mount finish its
    // self-tests before the next round covers the page again
    await host.until(() => host.ops("surface.open").length > opens, `remounted after round ${i + 1}`);
    await page.waitForTimeout(300);
  }
  const h = await host.until(() => (host.lastHealth("gamePage")?.["ok"] === false ? host.lastHealth("gamePage") : undefined), "gamePage failure", 4000);
  assert.match(String(h["reason"]), /more than 3 failed reattaches in 30 s/);
});

test("Quick Access: one Bathysphere tab lists the plugins; A opens a panel, B goes back, hiding or another tab closes it", async () => {
  await freshPage();
  await start();
  const timer = { plugin: "io.github.bob.timer", pluginName: "Timer", point: "quickAccessTab", id: "main", title: "Timer" };
  await host.push("l3.mounts", { points: [...MOUNTS.points, timer] });
  await qamHealth();
  const opens = (): number => host.ops("surface.open").filter((m) => m.p["surface"] === "quickAccessTab").length;
  const closes = (): number => host.ops("surface.close").filter((m) => m.p["surface"] === "quickAccessTab").length;
  await host.fake("qam(true)");
  await host.until(() => host.value<boolean>(`!!document.querySelector('[data-label="qamtab:${QAM_KEY}"]')`), "our tab in the tab list");
  // one tab for both plugins, with the host's title and icon
  assert.deepEqual(
    await host.value<string[]>(`[...document.querySelectorAll(".qam-tab")].map((t) => t.dataset.label + "=" + t.textContent + (t.querySelector("svg") ? "+icon" : ""))`),
    ["qamtab:notifications=Notifications", "qamtab:settings=Quick Settings", `qamtab:${QAM_KEY}=Bathysphere+icon`],
  );
  await host.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await host.until(() => host.value<boolean>(`!!document.querySelector(".bathysphere-l3-qam-list")`), "the list");
  assert.equal(await host.value<string>(`document.querySelector('[data-tab-key="${QAM_KEY}"] ._fakeQamTitle')?.textContent`), "Bathysphere");
  assert.deepEqual(await host.value<string[]>(`[...document.querySelectorAll(".bathysphere-l3-qam-entry")].map((e) => e.textContent)`), ["Notes", "Timer"]);
  assert.equal(opens(), 0, "no panel is open while the list shows");
  // from the tab list, Steam's nav reaches the list; A on Notes opens its panel and moves focus into it
  assert.equal(await host.fake(`focusLabel(${JSON.stringify(`qamtab:${QAM_KEY}`)})`), true);
  await host.fake(`press("RIGHT")`);
  assert.equal(await host.fake("focused()"), QAM_ENTRY, `log: ${(await host.fake<string[]>("log()")).join(" | ")}`);
  await host.fake(`press("A")`);
  const open = await host.until(() => host.ops("surface.open").find((m) => m.p["surface"] === "quickAccessTab"), "surface.open");
  assert.deepEqual(open.p, { plugin: PLUGIN, surface: "quickAccessTab", id: "qam", ctx: {} });
  await host.until(() => host.value<boolean>(`document.querySelector(".qam-panel").textContent.includes("Section qam")`), "the panel's tree");
  assert.equal(await host.value<string>(`document.querySelector(".bathysphere-l3-qam-title").textContent`), "Notes");
  // the tab's title is in Steam's Quick Access title class, the plugin's name with a back control over its panel (not
  // a bare string, small, grey and flush left)
  const heading = `document.querySelector('[data-tab-key="${QAM_KEY}"] .bathysphere-l3-qam-heading')`;
  assert.deepEqual(await host.value<string[]>(`[...${heading}.classList]`), ["bathysphere-l3-qam-heading", "_fakeQamTitle"]);
  assert.equal(await host.value<string>(`${heading}.textContent`), "Notes");
  assert.equal(await host.value<boolean>(`!!${heading}.querySelector(".bathysphere-l3-qam-back")`), true);
  await host.until(() => host.value<boolean>(`!!document.activeElement?.closest(".bathysphere-l3-qam-slot")`), "focus in the panel");
  await page.screenshot({ path: join(SHOTS, "qam.png") });
  // B, which the plugin's tree leaves unused, goes back to the list and to Notes there
  assert.equal(await host.fake(`press("B")`), true);
  await host.until(() => closes() === 1, "surface.close on B");
  await host.until(async () => (await host.fake("focused()")) === QAM_ENTRY, "focus back on Notes");
  assert.equal(await host.fake("qamShown()"), true, "B went back to the list, the menu stays");
  // chosen again; another tab closes it, the tab shown again opens it again, hiding the menu closes it
  await host.fake(`press("A")`);
  await host.until(() => opens() === 2, "opened again");
  await host.fake(`qam(true, "notifications")`);
  await host.until(() => closes() === 2, "surface.close on tab change");
  await host.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await host.until(() => opens() === 3, "reopened with the tab");
  await host.fake("qam(false)");
  await host.until(() => closes() === 3, "closed on hide");
  // Shown again on our tab: the body builds its list anew and picks its tab before ours is in it;
  // it renders once more, and our tab, with the plugin still chosen, is the one shown.
  await host.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await host.until(() => opens() === 4, "reopened with a new list");
  assert.equal(await host.value<string>(`document.querySelector(".bathysphere-l3-qam-title")?.textContent ?? ""`), "Notes");
  // No plugin has a tab any more: ours leaves the list at the menu's next render, the menu open.
  await host.push("l3.mounts", { points: MOUNTS.points.filter((p) => p.point !== "quickAccessTab") });
  await host.fake(`qam(true, "notifications")`);
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector('[data-label="qamtab:${QAM_KEY}"]')`)), "our tab gone");
  assert.deepEqual(pageErrors, []);
});

test("Quick Access in a view of its own (Steam: a browser view's document): the plugin's tree and its styles are made there", async () => {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  await ctx.addInitScript("window.__qamInFrame = true");
  const errors: string[] = [];
  const o = await openFakeSteam(ctx, "/routes/library/home", errors);
  const h = o.host;
  await h.injectShim();
  await h.until(() => h.ops("hello").length > 0, "hello");
  assert.match(await h.injectL3({ clstamp: CLSTAMP, bundler: "webpack", pack: testPack("webpack") }), /started/);
  await h.push("l3.mounts", MOUNTS);
  const frame = `document.getElementById("qam-frame").contentDocument`;
  await h.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await h.until(() => h.value<boolean>(`!!${frame}.querySelector(".bathysphere-l3-qam-list")`), "the list in the view's document");
  // the title's host style is there with the list, before any panel opens
  assert.equal(await h.value<string>(`getComputedStyle(${frame}.querySelector(".bathysphere-l3-qam-heading")).display`), "flex");
  assert.equal(await h.fake(`focusLabel(${JSON.stringify(QAM_ENTRY)})`), true);
  await h.fake(`press("A")`);
  await h.until(() => h.value<boolean>(`${frame}.querySelector(".qam-panel")?.textContent.includes("Section qam") ?? false`), "the tree in the view's document");
  assert.deepEqual(
    await h.value<boolean[]>(`[${frame}.querySelector(".bathysphere-l3-qam-slot [data-bathysphere-l3-render]")?.ownerDocument === ${frame}, ${frame}.adoptedStyleSheets.length > 0, document.adoptedStyleSheets.length > 0]`),
    [true, true, false],
  );
  assert.deepEqual(errors, []);
  await ctx.close();
});

test("Quick Access tab: teardown (the shim is re-injected) restores Steam's renderer", async () => {
  const wrapped = await host.value<boolean>(`(() => { const bv = window.__fakeReq("30001").Gt; return !String(bv.type).includes("QuickAccessMenuBrowserView"); })()`);
  assert.equal(wrapped, true, "the memo's type is our wrapper");
  await host.injectShim(); // the old shim stops: its port closes, shim-l3 tears down
  await host.until(() => host.value<boolean>(`String(window.__fakeReq("30001").Gt.type).includes("QuickAccessMenuBrowserView")`), "restored");
  await host.fake("qam(true)");
  await page.waitForTimeout(100);
  assert.equal(await host.value<boolean>(`!!document.querySelector('[data-label="qamtab:${QAM_KEY}"]')`), false, "no tab after teardown");
});

// Another loader's Quick Access tab (Decky's on the device, key 999): its wrapper replaces the renderer's type.
const OTHER_TABS = ["qamtab:notifications", "qamtab:settings", "qamtab:999", `qamtab:${QAM_KEY}`];
const OUR_TABS = ["qamtab:notifications", "qamtab:settings", `qamtab:${QAM_KEY}`];
const qamTabs = (): Promise<string[]> => host.value<string[]>(`[...document.querySelectorAll(".qam-tab")].map((t) => t.dataset.label)`);
/** The menu, drawn again until its tab buttons are `want` (the point looks every 2 s). */
const tabsBecome = (want: string[], what: string): Promise<boolean> =>
  host.until(async () => (await host.fake("qam(true)"), JSON.stringify(await qamTabs()) === JSON.stringify(want)), what);
/** Our tab's panel is in the panels too, and A on the plugin opens it. */
async function ourPanelOpens(): Promise<void> {
  await host.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await host.until(() => host.value<boolean>(`!!document.querySelector(".qam-panel .bathysphere-l3-qam-list")`), "our list in the panels");
  assert.equal(await host.fake(`focusLabel(${JSON.stringify(QAM_ENTRY)})`), true);
  await host.fake(`press("A")`);
  await host.until(() => host.value<boolean>(`document.querySelector(".qam-panel")?.textContent.includes("Section qam") ?? false`), "our plugin's panel");
}

test("Quick Access: injected again (hostd restarted), the tab is back though Steam draws only the menu's body when it opens", async () => {
  await freshPage();
  // as on the device: opening the menu draws its body again, not the renderer our wrapper is on
  await host.fake("set({ qamStore: true })");
  await start();
  await host.fake("set({ qamGen: 1 })"); // the menu's view comes up: the renderer is drawn, through our wrapper
  await qamHealth();
  await ourPanelOpens();
  // as hostd shutting down: it unmounts shim-l3's UI, then stops the shim; the new hostd injects anew
  await host.push("l3.mounts", { points: [] });
  await page.waitForTimeout(100);
  await start(); // the old shim-l3 tears down with our tab selected; the new one starts
  await tabsBecome(OUR_TABS, "our tab back after the restart");
  await ourPanelOpens();
  assert.deepEqual(pageErrors, []);
});

test("Quick Access: a plugin's icon shows though the window that was Steam's main one when shim-l3 started has closed", async () => {
  await freshPage();
  // Desktop Mode before Big Picture opens: the main window is the desktop one, which closes when Big Picture opens
  // (its URL API then throws), else the icons are gone.
  await host.value(`(window.g_PopupManager = { GetPopups: () => [{ GetName: () => "SP Desktop_uid0", window: { document, URL: { createObjectURL() { throw new Error("the window closed"); }, revokeObjectURL() {} }, Blob } }] }, true)`);
  host.answers.set("media.get", () => ({ mime: "image/png", data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==" }));
  await start();
  await host.push("l3.mounts", { points: [] });
  await host.push("l3.mounts", { points: MOUNTS.points.map((p) => (p.point === "quickAccessTab" ? { ...p, icon: "asset:icon.png" } : p)) });
  await qamHealth();
  await host.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await host
    .until(() => host.value<boolean>(`/^blob:/.test(document.querySelector(".bathysphere-l3-qam-entry img")?.src ?? "")`), "the icon")
    .catch(async (e) => assert.fail(`${e}: ${host.ops("media.get").length} media.get; ${await host.value<string>(`document.querySelector(".bathysphere-l3-qam-entry")?.outerHTML ?? "no entry"`)}`));
});

test("Quick Access beside another loader's tab, its wrapper there first: found from the tab panels, both tabs show, A opens ours", async () => {
  await freshPage();
  await host.fake("otherLoader()");
  await start();
  const h = await qamHealth();
  assert.equal(h["ok"], true, JSON.stringify(h));
  assert.match(String(h["reason"]), /found from its tab panels/);
  assert.deepEqual(await qamTabs(), OTHER_TABS);
  await ourPanelOpens();
  assert.deepEqual(pageErrors, []);
});

test("Quick Access: another loader's wrapper put on after ours, around Steam's renderer, drops our tab; the next check wraps it again", async () => {
  await freshPage();
  await start();
  assert.equal((await qamHealth())["reason"], undefined, "found by its marker");
  await tabsBecome(OUR_TABS, "our tab");
  await host.fake("otherLoader()");
  await tabsBecome(OTHER_TABS, "both tabs again");
  await host.until(() => host.lastHealth("quickAccessTab")?.["reason"] === "wrapped again over another loader's wrapper", "health after the menu drew our tab again");
  await ourPanelOpens();
  // the loader unpatches (Steam's renderer back on the memo) while ours is on top: its stale
  // wrapper leaves the menu, ours stays
  await host.fake(`otherLoader("off")`);
  await tabsBecome(OUR_TABS, "only our tab");
  assert.deepEqual(pageErrors, []);
});

test("Quick Access: another loader's wrapper put on around ours finds Steam's body; ours goes on top again, both tabs show", async () => {
  await freshPage();
  await start();
  await qamHealth();
  await tabsBecome(OUR_TABS, "our tab");
  await host.fake(`otherLoader("current")`);
  await tabsBecome(OTHER_TABS, "both tabs");
  await ourPanelOpens();
  assert.equal(host.lastHealth("quickAccessTab")?.["ok"], true);
  assert.deepEqual(pageErrors, []);
});

test("Quick Access: only the menu renderer is wrapped, not the memos below it; another window's modal root drawing on its own leaves the point healthy", async () => {
  await freshPage();
  await start();
  await qamHealth();
  await host.fake("qam(false)");
  for (let i = 0; i < 4; i++) {
    await host.fake("tick()");
    await page.waitForTimeout(50);
  }
  await page.waitForTimeout(200);
  assert.deepEqual(host.lastHealth("quickAccessTab"), { point: "quickAccessTab", ok: true });
  await tabsBecome(OUR_TABS, "our tab");
  assert.deepEqual(pageErrors, []);
});

test("library context menu: our entry is added and runs menu.run with the appid", async () => {
  await freshPage();
  await start();
  await host.until(() => host.lastHealth("contextMenu"), "menu health");
  await host.fake("set({ menuFor: 570 })");
  await host.until(() => host.value<boolean>(`!!document.querySelector('[data-label="menu:Pin note"]')`), "our entry");
  assert.equal(await host.fake(`selectMenu("Pin note")`), true);
  const run = await host.until(() => host.ops("menu.run")[0], "menu.run");
  assert.deepEqual(run.p, { plugin: PLUGIN, id: "pin", ctx: { appid: 570 } });
  // Steam's own entries are still there
  assert.equal(await host.value<boolean>(`!!document.querySelector('[data-label="menu:Play"]')`), true);
  // and ours stay when Steam draws the open menu again
  await host.fake("redrawMenu()");
  await page.waitForTimeout(100);
  assert.equal(await host.value<boolean>(`!!document.querySelector('[data-label="menu:Pin note"]')`), true);
  assert.deepEqual(pageErrors, []);
});

test("library context menu: without the component that opens it, our entry is there from the second menu on", async () => {
  await freshPage();
  const pack = testPack("webpack") as unknown as Pack;
  (pack.lookups.find((l) => l.id === "contextMenu.libraryAppOpener") as Lookup & { kind: "component" }).find.props = ["notInThisBuild"];
  await start(pack);
  await host.until(() => host.lastHealth("contextMenu"), "menu health");
  const ours = () => host.value<boolean>(`!!document.querySelector('[data-label="menu:Pin note"]')`);
  await host.fake("set({ menuFor: 570 })");
  await page.waitForTimeout(200);
  assert.equal(await ours(), false, "the menu that was met");
  await host.fake("set({ menuFor: null })");
  await host.fake("set({ menuFor: 570 })");
  await host.until(ours, "our entry");
  assert.deepEqual(pageErrors, []);
});

test("home suggestion: the game first in Steam's recent games with its line; changes draw at once; off, Steam's row", async () => {
  await freshPage();
  await start();
  await host.until(() => host.lastHealth("homeSuggestion"), "home health");
  const cards = () => host.value<number[]>(`[...document.querySelectorAll("[data-card]")].map((c) => Number(c.getAttribute("data-card")))`);
  const label = () => host.value<string | null>(`document.querySelector('[data-card] [data-bathysphere="home-suggestion"]')?.textContent ?? null`);
  const suggest = (id: string, title: string) => host.push("l3.mounts", { points: [...MOUNTS.points, { plugin: PLUGIN, pluginName: "Notes", point: "homeSuggestion", id, title }] });
  await suggest("413150", "Because you played Portal 2");
  // the wrap applies from the section's next draw
  await page.waitForTimeout(400);
  await host.fake("set({})");
  await host.until(async () => (await cards())[0] === 413150, "the game first");
  assert.deepEqual(await cards(), [413150, 570, 620]);
  assert.equal(await label(), "Because you played Portal 2");
  assert.equal(await host.value<string | null>(`document.querySelector('[data-card="570"] [data-bathysphere]')?.textContent ?? null`), null, "only its card has the line");
  // another game: drawn again without Steam drawing the section
  await suggest("620", "Owned since March 2021, never played");
  await host.until(async () => (await cards()).join() === "620,570", "the new one first, once");
  assert.equal(await label(), "Owned since March 2021, never played");
  // none: Steam's row
  await host.push("l3.mounts", MOUNTS);
  await host.until(async () => (await cards()).join() === "570,620", "Steam's order");
  assert.equal(await label(), null);
  assert.deepEqual(pageErrors, []);
});

test("home suggestion: a row that fails with ours shows Steam's and pauses the point, which puts Steam's component back", async () => {
  await freshPage();
  await start();
  await host.until(() => host.lastHealth("homeSuggestion"), "home health");
  await host.push("l3.mounts", { points: [...MOUNTS.points, { plugin: PLUGIN, pluginName: "Notes", point: "homeSuggestion", id: "413150", title: "throw" }] });
  await page.waitForTimeout(400);
  await host.fake("set({})");
  const h = await host.until(() => (host.lastHealth("homeSuggestion")?.["ok"] === false ? host.lastHealth("homeSuggestion") : undefined), "paused");
  assert.match(String(h["reason"]), /failed/);
  await host.fake("set({})");
  await host.until(async () => (await host.value<string>(`[...document.querySelectorAll("[data-card]")].map((c) => c.getAttribute("data-card")).join()`)) === "570,620", "Steam's row");
});

test("shim-l3 installs once per injection: a second load is inert (one tab, one slot)", async () => {
  await freshPage();
  await start();
  await qamHealth();
  const n = host.ops("l3.health").length;
  assert.equal(await host.injectL3({ clstamp: CLSTAMP, bundler: "webpack", pack: testPack("webpack") }), "inert: no port");
  await host.push("l3.mounts", MOUNTS);
  await page.waitForTimeout(200);
  assert.equal(host.ops("l3.health").length, n, "the second load sent nothing");
  await host.fake("qam(true)");
  await host.until(() => host.value<boolean>(`!!document.querySelector('[data-label="qamtab:${QAM_KEY}"]')`), "tab");
  assert.equal(await host.value<number>(`document.querySelectorAll('[data-label="qamtab:${QAM_KEY}"]').length`), 1);
  await host.fake(`navigate("/routes/library/app/570")`);
  await host.until(() => host.value<boolean>(`!!document.querySelector("[data-bathysphere-l3-gamepage]")`), "slot");
  assert.equal(await host.value<number>(`document.querySelectorAll("[data-bathysphere-l3-gamepage]").length`), 1);
});

test("a wrong boot object or a build mismatch fails the resolver (and nothing mounts)", async () => {
  await freshPage();
  await host.injectShim();
  await host.until(() => host.ops("hello").length > 0, "hello");
  await host.injectL3({ clstamp: "11272995", bundler: "webpack", pack: testPack("webpack") });
  const h = await host.until(() => host.lastHealth("resolver"), "resolver");
  assert.equal(h["ok"], false);
  assert.match(String(h["reason"]), /build mismatch/);
  await freshPage();
  await host.injectShim();
  await host.injectL3({ clstamp: CLSTAMP, bundler: "webpack", pack: testPack("vite") });
  const h2 = await host.until(() => host.lastHealth("resolver"), "resolver");
  assert.equal(h2["ok"], false);
  assert.match(String(h2["reason"]), /no pack applies/);
  // started without the shim's port (not through its handler): inert, nothing sent
  const src = (await import("./hostd")).L3;
  const r = await host.cdp.send("Runtime.evaluate", { expression: `(${src})(null, {})`, returnByValue: true });
  assert.deepEqual((r.result as { value?: unknown }).value, { status: "inert: no port", pack: null });
});
