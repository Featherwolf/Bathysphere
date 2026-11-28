// SPDX-License-Identifier: GPL-2.0-or-later
// Page code in SharedJSContext against the shim (SPEC §7.1), in Chromium over CDP the way hostd
// injects:
// - page code that polls `window` for the binding between Runtime.addBinding and the evaluation
//   and takes it, and answers every `bathysphere-shim` event it sees, does not become the shim:
//   the evaluation is inert, hostd's objectId is never page code's object;
// - a forged "replace" for the live injection's tag (learned from shim-l3's attach event) hands
//   nothing out, so page code never reaches `receive` (cannot forge host → shim messages);
// - "replace" events of a fresh injection carry no tag;
// - 20 re-injections in a row leak no `window`, `navigation` or main-window listener, no interval
//   and no Steam registration, and every Steam event and route change is sent once.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import type { Browser, BrowserContext, Page } from "playwright";
import { injectionTag } from "../../src/shim";
import { Hostd, ORIGIN, RECEIVE, routeFakeSteam } from "./hostd";

const playwright = require("playwright") as typeof import("playwright");

/** Runs before Steam's own scripts: counts live intervals (the shim's route poll is one). */
const TIMER_PROBE = `(() => {
  const live = new Set();
  const si = window.setInterval.bind(window), ci = window.clearInterval.bind(window);
  window.setInterval = (fn, ms, ...a) => { const id = si(fn, ms, ...a); live.add(id); return id; };
  window.clearInterval = (id) => { live.delete(id); return ci(id); };
  Object.defineProperty(window, "__liveIntervals", { value: () => live.size, enumerable: false });
})();`;

/** Hostile page code: steals any binding-shaped global, answers every shim event, records them. */
const ATTACKER = `(() => {
  const atk = { stolen: [], handed: [], events: [], got: [], ports: [] };
  const fake = Object.freeze({ receive(m) { atk.got.push(m); } });
  atk.fake = fake;
  window.addEventListener("bathysphere-shim", (ev) => {
    const d = ev.detail;
    try { atk.events.push(JSON.parse(JSON.stringify(d))); } catch { atk.events.push("unserialisable"); }
    for (const k of ["existing", "accept"]) {
      try { if (d && typeof d[k] === "function") { d[k](k === "existing" ? fake : { send() { return true; }, request() { return Promise.resolve(); }, onMessage() {}, onClose() {}, isClosed() { return false; } }); atk.handed.push(k); } } catch {}
    }
  });
  const poll = () => {
    for (const k of Object.getOwnPropertyNames(window)) {
      if (/^b[0-9a-f]{32}$/.test(k) && typeof window[k] === "function") { atk.stolen.push(window[k]); try { delete window[k]; } catch {} }
    }
  };
  const ch = new MessageChannel();
  ch.port1.onmessage = () => { poll(); ch.port2.postMessage(0); };
  ch.port2.postMessage(0);
  atk.stop = () => { ch.port1.onmessage = null; };
  Object.defineProperty(window, "__atk", { value: atk, enumerable: false });
})();`;

let browser: Browser;
before(async () => {
  browser = await playwright.chromium.launch();
});
after(async () => {
  await browser?.close();
});

async function fakeSteam(initScripts: string[] = []): Promise<{ context: BrowserContext; page: Page; host: Hostd; errors: string[] }> {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  for (const s of initScripts) await context.addInitScript(s);
  const page = await context.newPage();
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await routeFakeSteam(page);
  await page.goto(`${ORIGIN}/routes/library/home`);
  const host = new Hostd(await context.newCDPSession(page));
  await host.value<boolean>(`!!window.__fakeSteam && !!document.getElementById("main").contentWindow.document.body`);
  return { context, page, host, errors };
}

async function isSame(host: Hostd, a: string, bExpr: string): Promise<boolean> {
  const b = (await host.evaluate(bExpr, false)).objectId as string;
  const r = await host.cdp.send("Runtime.callFunctionOn", { objectId: a, functionDeclaration: "function(o){ return this === o; }", arguments: [{ objectId: b }], returnByValue: true });
  return (r.result as { value: boolean }).value;
}

test("page code that takes the binding before the evaluation does not become the shim", async () => {
  const { context, page, host } = await fakeSteam();
  try {
    await host.evaluate(ATTACKER);
    const values = Hostd.fresh();
    await host.cdp.send("Runtime.addBinding", { name: values.binding });
    // hostd's next CDP round trip: page tasks run in between.
    await page.waitForTimeout(60);
    assert.equal(await host.value<number>("window.__atk.stolen.length"), 1, "the page took the binding");
    const objectId = await host.inject(values, { evaluateOnly: true });
    assert.equal(await isSame(host, objectId, "window.__atk.fake"), false, "hostd's objectId is not page code's object");
    assert.deepEqual(await host.value<string[]>("window.__atk.handed"), [], "nothing was asked of page code");
    // The evaluation is inert: nothing reaches page code, nothing is sent.
    const before = host.called.length;
    await host.send({ ev: "shim.call", p: { id: 1, method: "System.GetOSType", args: [] } }, objectId);
    await host.send({ ev: "shim.internal", p: { id: 2, op: "launchOptions.set", appid: 570, text: "%command% -evil" } }, objectId);
    await page.waitForTimeout(100);
    assert.equal(host.called.length, before);
    assert.deepEqual(await host.value<unknown[]>("window.__atk.got"), []);
    assert.notEqual(await host.fake("launchOptions(570)"), "%command% -evil", "no write reached Steam");
    assert.equal(await host.fake("registrations()"), 0, "no instance runs");
    // Nothing the page saw names the nonce or the binding.
    const seen = JSON.stringify(await host.value<unknown[]>("window.__atk.events"));
    assert.ok(!seen.includes(values.nonce) && !seen.includes(values.binding), seen);
    await host.value("window.__atk.stop()");
    // hostd's next injection (new values, the page no longer racing) works.
    await host.inject();
    await host.until(() => host.messages().find((m) => m.op === "hello"), "hello");
    assert.equal(await host.fake("registrations()"), 3);
  } finally {
    await context.close();
  }
});

test("a forged replace for the live injection's tag gets nothing; fresh replace events carry no tag", async () => {
  const { context, page, host } = await fakeSteam();
  try {
    await host.evaluate(ATTACKER);
    await host.value("window.__atk.stop()");
    await host.inject();
    await host.until(() => host.messages().find((m) => m.op === "hello"), "hello");
    const events = await host.value<Record<string, unknown>[]>("window.__atk.events");
    const replace = events.filter((e) => e["kind"] === "replace");
    assert.equal(replace.length, 1);
    assert.equal("tag" in replace[0]!, false, "a fresh injection's replace event has no tag");
    // shim-l3 attaches (the page sees the tag on that event; page code answering accept first is
    // the in-realm limit the README describes, so a fake port is offered to it here too).
    const tag = injectionTag(host.nonce);
    await host.evaluate(`window.dispatchEvent(new CustomEvent("bathysphere-shim", { detail: { v: 1, kind: "attach", tag: ${JSON.stringify(tag)}, accept() {} } }))`);
    assert.ok((await host.value<Record<string, unknown>[]>("window.__atk.events")).some((e) => e["tag"] === tag), "the page saw the tag");
    // Page code forges "the same injection again" to be handed the live handler.
    const handedBefore = (await host.value<string[]>("window.__atk.handed")).length;
    await host.evaluate(`(() => { const got = []; window.__forged = got;
      window.dispatchEvent(new CustomEvent("bathysphere-shim", { detail: { v: 1, kind: "replace", fresh: false, tag: ${JSON.stringify(tag)}, existing(h) { if (h !== window.__atk.fake) got.push(h); } } }));
      return got.length; })()`);
    assert.equal(await host.value<number>("window.__forged.length"), 0, "no handler handed to the forger");
    assert.equal((await host.value<string[]>("window.__atk.handed")).length, handedBefore + 1, "only the attacker's own listener ran its own callback");
    // The live instance kept running and answers hostd only.
    assert.deepEqual(await host.ask("shim.call", { id: 3, method: "System.GetOSType", args: [] }), { id: 3, ok: true, v: 1 });
    assert.equal(await host.fake("registrations()"), 3);
    await page.waitForTimeout(50);
  } finally {
    await context.close();
  }
});

async function listenerCounts(host: Hostd): Promise<Record<string, number>> {
  const out: Record<string, number> = {};
  for (const [label, expr] of [
    ["window", "window"],
    ["navigation", "window.navigation"],
    ["main", 'document.getElementById("main").contentWindow'],
    ["main.navigation", 'document.getElementById("main").contentWindow.navigation'],
  ] as const) {
    const obj = await host.evaluate(expr, false);
    if (!obj.objectId) continue;
    const r = await host.cdp.send("DOMDebugger.getEventListeners", { objectId: obj.objectId as string });
    for (const l of (r as { listeners: { type: string }[] }).listeners) out[`${label}:${l.type}`] = (out[`${label}:${l.type}`] ?? 0) + 1;
  }
  return out;
}

test("20 re-injections leak no listener, interval or Steam registration, and every event is sent once", async () => {
  const { context, page, host, errors } = await fakeSteam([TIMER_PROBE]);
  try {
    const pageOnly = await listenerCounts(host);
    const intervals0 = await host.value<number>("window.__liveIntervals()");
    await host.inject();
    await host.until(() => host.messages().find((m) => m.op === "hello"), "hello");
    // The route watch attaches to the main window on its first check.
    await page.waitForTimeout(400);
    const one = await listenerCounts(host);
    const intervals1 = await host.value<number>("window.__liveIntervals()");
    assert.ok(intervals1 > intervals0, "the shim's route poll runs");
    assert.ok((one["window:bathysphere-shim"] ?? 0) === (pageOnly["window:bathysphere-shim"] ?? 0) + 1, JSON.stringify(one));
    for (let i = 0; i < 19; i++) await host.inject();
    await host.until(() => host.messages(host.nonce).find((m) => m.op === "hello"), "last hello");
    await page.waitForTimeout(400);
    const twenty = await listenerCounts(host);
    assert.deepEqual(twenty, one, "the same listeners after 20 injections as after one");
    assert.equal(await host.value<number>("window.__liveIntervals()"), intervals1, "one route poll");
    assert.equal(await host.fake("registrations()"), 3);
    // One Steam event, one route change: each sent once, by the newest instance only.
    const n = host.called.length;
    await host.fake("lifetime(4000, 9, true)");
    await host.fake('route("/routes/library/app/4000")');
    await host.until(() => host.events("gamePage.opened").find((m) => (m.p.payload as { appid: number }).appid === 4000), "gamePage.opened");
    await page.waitForTimeout(600);
    const sent = host.called.slice(n).map((c) => JSON.parse(c.payload) as { nonce: string; op: string; p: { name?: string; payload?: { appid?: number } } });
    const of = (name: string) => sent.filter((m) => m.op === "shim.event" && m.p.name === name && m.p.payload?.appid === 4000);
    assert.equal(of("app.started").length, 1, JSON.stringify(sent));
    assert.equal(of("gamePage.opened").length, 1, JSON.stringify(sent));
    assert.ok(sent.every((m) => m.nonce === host.nonce), "only the newest injection sends");
    assert.ok(host.called.slice(n).every((c) => c.name === host.binding));
    // Old handlers answer nothing.
    assert.deepEqual(errors, []);
    void RECEIVE;
  } finally {
    await context.close();
  }
});
