// SPDX-License-Identifier: GPL-2.0-or-later
// shim-store.js in Chromium, injected the way hostd injects it (SPEC §7.4): an isolated world, the binding only
// there, the bundle evaluated in that world. The page's own scripts see neither the binding nor what is drawn.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { after, before, test } from "node:test";
import { fileURLToPath } from "node:url";
import type { Browser, CDPSession, Page } from "playwright";

const playwright = require("playwright") as typeof import("playwright");
const BUNDLE = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "..", "dist/shim-store.js"), "utf8");

let browser: Browser;
let page: Page;
let cdp: CDPSession;
let handler: string;
const sent: { id?: number; op: string; p: Record<string, unknown> }[] = [];
const BINDING = `b${"1".repeat(32)}`;
const NONCE = "2".repeat(64);

before(async () => {
  browser = await playwright.chromium.launch();
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  page = await context.newPage();
  // The page defines the name the host once had as a custom element of its own, to grab its internals.
  const grab = `customElements.define("bathysphere-store", class extends HTMLElement { constructor() { super(); window.__grabbed = this.attachInternals(); } });`;
  await page.setContent(`<!doctype html><title>Portal 2 on Steam</title><script>${grab}</script><p id=page>A store page</p>`);
  cdp = await context.newCDPSession(page);
  const tree = await send<{ frameTree: { frame: { id: string } } }>("Page.getFrameTree");
  const world = await send<{ executionContextId: number }>("Page.createIsolatedWorld", { frameId: tree.frameTree.frame.id, worldName: "bathysphere", grantUniversalAccess: false });
  cdp.on("Runtime.bindingCalled", (p) => {
    const e = p as unknown as { name: string; payload: string; executionContextId: number };
    if (e.name === BINDING && e.executionContextId === world.executionContextId) sent.push(JSON.parse(e.payload));
  });
  await cdp.send("Runtime.addBinding", { name: BINDING, executionContextName: "bathysphere" });
  const source = BUNDLE.replace('"__BATHYS_SHIM_BINDING__"', JSON.stringify(BINDING)).replace('"__BATHYS_SHIM_NONCE__"', JSON.stringify(NONCE));
  const r = await send<{ result: { objectId: string } }>("Runtime.evaluate", { expression: source, contextId: world.executionContextId, returnByValue: false });
  handler = r.result.objectId;
});
after(async () => {
  await browser?.close();
});

const send = <T>(method: string, params?: Record<string, unknown>): Promise<T> => cdp.send(method, params) as unknown as Promise<T>;
const tell = (m: unknown) => cdp.send("Runtime.callFunctionOn", { objectId: handler, functionDeclaration: "function(m){this.receive(m)}", arguments: [{ value: JSON.stringify(m) }] });
async function next(op: string): Promise<{ id?: number; op: string; p: Record<string, unknown> }> {
  for (let i = 0; i < 100; i++) {
    const at = sent.findIndex((m) => m.op === op);
    if (at >= 0) return sent.splice(at, 1)[0]!;
    await new Promise((r) => setTimeout(r, 20));
  }
  throw new Error(`no ${op}`);
}
/** All text in the document, closed shadow roots included (DevTools sees them, the page does not). */
async function allText(): Promise<string> {
  const { root } = await send<{ root: { nodeValue?: string; children?: unknown[]; shadowRoots?: unknown[] } }>("DOM.getDocument", { depth: -1, pierce: true });
  const out: string[] = [];
  const walk = (n: { nodeValue?: string; children?: unknown[]; shadowRoots?: unknown[] }) => {
    if (n.nodeValue) out.push(n.nodeValue);
    for (const c of [...(n.children ?? []), ...(n.shadowRoots ?? [])]) walk(c as typeof n);
  };
  walk(root);
  return out.join(" ");
}

test("a section is drawn where the page cannot reach it, and its events reach hostd", async () => {
  const hello = await next("hello");
  assert.equal((hello as unknown as { nonce: string }).nonce, NONCE);
  assert.deepEqual(hello.p, {});
  await tell({ id: hello.id, ok: true, v: { hostVersion: "0.1.0", api: "1.2.0" } });
  await tell({ ev: "store.sections", p: { appid: 620, sections: [{ plugin: "io.example.p", pluginName: "Example", id: "s", title: "S", position: "bottomRight" }] } });
  const open = await next("surface.open");
  assert.deepEqual(open.p, { plugin: "io.example.p", surface: "storePageSection", id: "s", ctx: { appid: 620 } });
  const tree = { type: "panel", children: [{ type: "text", text: "Hello store" }, { type: "button", label: "Press", onClick: "h:1" }] };
  await tell({ id: open.id, ok: true, v: { inst: 3, tree } });
  await page.waitForTimeout(100);
  assert.match(await allText(), /Hello store/);
  assert.match(await allText(), /Example · Bathysphere plugin/);
  assert.equal(await page.evaluate(`document.activeElement === document.body`), true, "nothing is focused on open");
  const seen = await page.evaluate(`(() => {
    const h = document.documentElement.lastElementChild;
    return { binding: typeof window["${BINDING}"], host: !!h, shadow: h ? h.shadowRoot : "none", text: document.documentElement.innerText.includes("Hello store"), grabbed: typeof window.__grabbed };
  })()`);
  assert.deepEqual(seen, { binding: "undefined", host: true, shadow: null, text: false, grabbed: "undefined" }, "the page sees only the host element");

  // A press: shim-store forwards it as ui.event for the instance.
  await cdp.send("DOM.getDocument", { depth: -1, pierce: true });
  const found = await send<{ searchId: string; resultCount: number }>("DOM.performSearch", { query: "Press", includeUserAgentShadowDOM: true });
  assert.ok(found.resultCount >= 1);
  const [nodeId] = (await send<{ nodeIds: number[] }>("DOM.getSearchResults", { searchId: found.searchId, fromIndex: 0, toIndex: 1 })).nodeIds;
  type Box = { model: { content: number[] } };
  const q = await send<Box>("DOM.getBoxModel", { nodeId }).catch(async () => {
    const parent = await send<{ node: { parentId: number } }>("DOM.describeNode", { nodeId });
    return send<Box>("DOM.getBoxModel", { nodeId: parent.node.parentId });
  });
  const c = q.model.content;
  await page.mouse.click((c[0]! + c[2]!) / 2, (c[1]! + c[5]!) / 2);
  const ev = await next("ui.event");
  assert.deepEqual(ev.p, { plugin: "io.example.p", surface: "storePageSection", id: "s", inst: 3, handler: "h:1" });

  // A new tree for the instance, then no sections: the instance is closed and nothing is left.
  await tell({ ev: "surface.tree", p: { plugin: "io.example.p", surface: "storePageSection", id: "s", inst: 3, tree: { type: "panel", children: [{ type: "text", text: "Updated" }] } } });
  await page.waitForTimeout(100);
  assert.match(await allText(), /Updated/);
  await tell({ ev: "store.sections", p: { appid: 620, sections: [] } });
  const close = await next("surface.close");
  assert.deepEqual(close.p, { plugin: "io.example.p", surface: "storePageSection", id: "s", inst: 3 });
  assert.doesNotMatch(await allText(), /Updated/);
});

test("a page that defines custom elements or removes the host cannot reach the sections", async () => {
  await page.evaluate(`document.documentElement.lastElementChild.remove()`);
  await page.waitForTimeout(50);
  assert.equal(await page.evaluate(`document.documentElement.lastElementChild.tagName`), "DIV", "the host is back");
});
