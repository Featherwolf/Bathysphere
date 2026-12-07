// SPDX-License-Identifier: GPL-2.0-or-later
// The route point (§7.3) in Chromium on the fake webpack-era page (fake/steam.ts: react-router's
// context and Steam's top-level route switch, which draws nothing for a path it does not know, and
// B going back at the root of the focus tree), injected over CDP after the real L2 shim as hostd
// does. Covered: route.open pushes /bathysphere/<plugin>/<id> on the router, the page is drawn in
// the switch's container in its own root under the host bar, focus moves into it, B goes back and
// the page closes; a covered bar fails the self-test, goes back and pauses the point.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import type { Browser, BrowserContext, Page } from "playwright";
import { CLSTAMP, MOUNTS, openFakeSteam, PLUGIN } from "./fakepage";
import { Hostd } from "./hostd";
import { testPack } from "./packs";

const playwright = require("playwright") as typeof import("playwright");
const ROUTE = { plugin: PLUGIN, pluginName: "Notes", point: "route", id: "board", title: "Board" };
const PATH = `/routes/bathysphere/${PLUGIN}/board`;

let browser: Browser;
let context: BrowserContext;
let page: Page;
let host: Hostd;
const pageErrors: string[] = [];

async function open(prepare = ""): Promise<void> {
  await page?.close().catch(() => undefined);
  const o = await openFakeSteam(context, "/routes/library/home", pageErrors);
  page = o.page;
  host = o.host;
  if (prepare) await host.value(prepare);
  await host.injectShim();
  await host.until(() => host.ops("hello").length > 0, "hello");
  assert.match(await host.injectL3({ clstamp: CLSTAMP, bundler: "webpack", pack: testPack("webpack") }), /started/);
  await host.push("l3.mounts", { points: [...MOUNTS.points, ROUTE] });
  assert.equal((await host.until(() => host.lastHealth("route"), "route health"))["ok"], !prepare);
}

const where = (): Promise<string> => host.value<string>("location.pathname");

before(async () => {
  browser = await playwright.chromium.launch();
  context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
});

after(async () => {
  await browser?.close();
});

test("route page: route.open opens the page in Steam's switch under the host bar, focus moves in, B goes back", async () => {
  await open();
  await host.fake(`focusLabel("home-item")`);
  await host.push("route.open", { plugin: PLUGIN, id: "board" });
  const opened = await host.until(() => host.ops("surface.open").find((m) => m.p["surface"] === "route"), "surface.open");
  assert.deepEqual(opened.p, { plugin: PLUGIN, surface: "route", id: "board", ctx: {} });
  assert.equal(await where(), PATH);
  // the host element is in the switch's container, which draws nothing else for this path
  const placed = await host.value<{ parent: string; siblings: number }>(`(() => {
    const h = document.querySelector("[data-bathysphere-l3-route]");
    return { parent: h.parentElement.className, siblings: h.parentElement.children.length };
  })()`);
  assert.deepEqual(placed, { parent: "TopLevelTransitionSwitch", siblings: 1 });
  await host.until(() => host.value<boolean>(`document.querySelector("[data-bathysphere-l3-route]").textContent.includes("Section board")`), "the tree");
  const bar = await host.value<string>(`document.querySelector("[data-bathysphere-l3-route] .bathysphere-l3-route-bar").textContent`);
  assert.equal(bar, "NotesBathysphere plugin");
  // the page lies between Steam's top bar and its footer, and the bar is not under the top bar
  // and its body text is Steam's own size (the page's 16 px), not grown with its width
  const box = await host.value<{ top: number; bottom: number; hit: boolean; font: string }>(`(() => {
    const r = document.querySelector("[data-bathysphere-l3-route]").getBoundingClientRect();
    const b = document.querySelector(".bathysphere-l3-route-bar");
    const q = b.getBoundingClientRect();
    const font = getComputedStyle(document.querySelector("[data-bathysphere-l3-route] .bs-root")).fontSize;
    return { top: r.top, bottom: r.bottom, hit: b.contains(document.elementFromPoint((q.left + q.right) / 2, (q.top + q.bottom) / 2)), font };
  })()`);
  assert.deepEqual(box, { top: 48, bottom: 752, hit: true, font: "16px" });
  // focus moved into the page; Steam-style nav reaches the plugin's stops
  await host.until(() => host.value<boolean>(`!!document.activeElement?.closest("[data-bathysphere-l3-route]")`), "focus in the page");
  assert.equal(await host.fake("slotStop()"), "k:b1");
  await host.fake(`press("RIGHT")`);
  assert.equal(await host.fake("slotStop()"), "k:b2");
  // A reaches the plugin
  await host.fake(`press("A")`);
  const ev = await host.until(() => host.ops("ui.event")[0], "ui.event");
  assert.deepEqual({ ...ev.p, inst: typeof ev.p["inst"] }, { plugin: PLUGIN, surface: "route", id: "board", inst: "number", handler: "h:2" });
  // B is left to Steam, which goes back: the page closes
  assert.equal(await host.fake(`press("B")`), true);
  await host.until(async () => (await where()) === "/routes/library/home", "back at the library");
  await host.until(() => host.value<boolean>(`!document.querySelector("[data-bathysphere-l3-route]")`), "the page gone");
  await host.until(() => host.ops("surface.close").find((m) => m.p["surface"] === "route"), "surface.close");
  // A page whose mount goes away (the plugin was disabled) closes, and Steam goes back from it.
  await host.push("route.open", { plugin: PLUGIN, id: "board" });
  await host.until(() => host.value<boolean>(`!!document.querySelector("[data-bathysphere-l3-route]")`), "the page again");
  await host.push("l3.mounts", MOUNTS);
  await host.until(async () => (await where()) === "/routes/library/home", "back when the mount went away");
  await host.until(() => host.value<boolean>(`!document.querySelector("[data-bathysphere-l3-route]")`), "the page gone again");
  assert.ok(host.health("route").every((h) => h["ok"] === true), JSON.stringify(host.health("route")));
  assert.deepEqual(pageErrors, []);
});

test("route page: a bar something covers fails the self-test, goes back and pauses the point", async () => {
  await open();
  await host.fake(`set({ coverSlot: true })`);
  await host.push("route.open", { plugin: PLUGIN, id: "board" });
  await host.until(async () => (await where()) === PATH, "the page path");
  const h = await host.until(() => host.health("route").find((x) => x["ok"] === false), "route health false", 8000);
  assert.match(String(h["reason"]), /elementFromPoint/);
  await host.until(async () => (await where()) === "/routes/library/home", "back at the library");
  assert.equal(await host.value<boolean>(`!document.querySelector("[data-bathysphere-l3-route]")`), true);
  // a paused point ignores route.open and sideMenus.close
  await host.fake("qam(true)");
  await host.push("route.open", { plugin: PLUGIN, id: "board" });
  await host.push("sideMenus.close", {});
  await new Promise((r) => setTimeout(r, 300));
  assert.equal(await where(), "/routes/library/home");
  assert.equal(await host.fake("qamShown()"), true);
});

test("route page: opening it closes Steam's side menus, sideMenus.close closes them, route.close goes back from it", async () => {
  await open();
  await host.fake("qam(true)");
  await host.push("route.open", { plugin: PLUGIN, id: "board" });
  await host.until(async () => (await where()) === PATH, "the page path");
  assert.equal(await host.fake("qamShown()"), false, "the side menu closed as the page opened");
  await host.fake("qam(true)");
  await host.push("sideMenus.close", {});
  await host.until(async () => !(await host.fake<boolean>("qamShown()")), "closed by sideMenus.close");
  assert.equal(await host.value<number>("window.SteamUIStore.closes"), 2);
  await host.until(() => host.value<boolean>(`!!document.querySelector("[data-bathysphere-l3-route]")`), "the page");
  // another route's or plugin's close does nothing; the page's own goes back, as B does
  await host.push("route.close", { plugin: PLUGIN, id: "other" });
  await host.push("route.close", { plugin: "io.github.bob.timer", id: "board" });
  await new Promise((r) => setTimeout(r, 300));
  assert.equal(await where(), PATH);
  await host.push("route.close", { plugin: PLUGIN, id: "board" });
  await host.until(async () => (await where()) === "/routes/library/home", "back at the library");
  await host.until(() => host.ops("surface.close").find((m) => m.p["surface"] === "route"), "surface.close");
  // with no page open it does nothing (no second step back)
  await host.push("route.close", { plugin: PLUGIN, id: "board" });
  await new Promise((r) => setTimeout(r, 300));
  assert.equal(await where(), "/routes/library/home");
  assert.deepEqual(pageErrors, []);
});

test("route point: a SteamUIStore without route.sideMenus's shape pauses the point", async () => {
  await open("window.SteamUIStore = { CloseSideMenus() {} }, true");
  assert.match(String(host.lastHealth("route")?.["reason"]), /route\.sideMenus/);
  await host.push("route.open", { plugin: PLUGIN, id: "board" });
  await new Promise((r) => setTimeout(r, 300));
  assert.equal(await where(), "/routes/library/home");
});

test("route point: injected over an open page while Steam lists its main window (whose own location is blank), it draws the page", async () => {
  await page?.close().catch(() => undefined);
  const o = await openFakeSteam(context, PATH, pageErrors);
  page = o.page;
  host = o.host;
  // As Steam does: the main window is a popup (an iterator of them) at about:blank; the route lives
  // in SharedJSContext's location.
  await host.value(`(window.g_PopupManager = { GetPopups: () => new Map([["SP BPM", { GetName: () => "SP BPM", window: { document, location: { pathname: "blank" } } }]]).values() }, true)`);
  await host.injectShim();
  await host.until(() => host.ops("hello").length > 0, "hello");
  assert.match(await host.injectL3({ clstamp: CLSTAMP, bundler: "webpack", pack: testPack("webpack") }), /started/);
  await host.push("l3.mounts", { points: [...MOUNTS.points, ROUTE] });
  await host.until(() => host.value<boolean>(`document.querySelector("[data-bathysphere-l3-route]")?.textContent.includes("Section board") ?? false`), "the page drawn");
  assert.deepEqual(pageErrors, []);
});
