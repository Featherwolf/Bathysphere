// SPDX-License-Identifier: GPL-2.0-or-later
// dist/shim.js in Chromium, injected over CDP the way hostd does (SPEC §7.1): a fake
// SharedJSContext page at https://steamloopback.host, Runtime.addBinding with a per-injection
// binding name, Runtime.evaluate of the bundle with the binding name and nonce embedded, the
// handler's objectId kept, host → shim messages through
// Runtime.callFunctionOn("function(m){this.receive(m)}"), shim → host messages from
// Runtime.bindingCalled, shim-l3's port taken through the handler, and the previous instance
// stopped through its handler before a re-injection. Only the Runtime domain is used. The shim is
// injected twice (a re-injection with new values, and the same injection evaluated again) and
// after a reload, and every message kind is exercised.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { after, before, test } from "node:test";
import type { Browser, BrowserContext, Page } from "playwright";
import { Hostd, L3_START, ORIGIN, PKG, RECEIVE, routeFakeSteam, SHIM, type Msg } from "./hostd";

const playwright = require("playwright") as typeof import("playwright");

let browser: Browser;
let context: BrowserContext;
let page: Page;
let host: Hostd;
const pageErrors: string[] = [];

before(async () => {
  browser = await playwright.chromium.launch();
  context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  page = await context.newPage();
  page.on("pageerror", (e) => pageErrors.push(String(e)));
  await routeFakeSteam(page);
  await page.goto(`${ORIGIN}/routes/library/home`);
  assert.equal(await page.title(), "SharedJSContext");
  host = new Hostd(await context.newCDPSession(page));
});

after(async () => {
  await browser?.close();
});

const code = (p: Msg["p"]): string | undefined => (p.ok === false ? p.e?.code : undefined);

test("injection: the bundle evaluates to the handler and leaves nothing on window", async () => {
  await host.value<boolean>(`!!document.getElementById("main").contentWindow.document.body`);
  const before = await host.value<string[]>("Object.getOwnPropertyNames(window)");
  await host.inject();
  const afterNames = await host.value<string[]>("Object.getOwnPropertyNames(window)");
  assert.deepEqual(afterNames.filter((n) => !before.includes(n)), [], "nothing new on window");
  assert.equal(await host.value<string>(`typeof window[${JSON.stringify(host.binding)}]`), "undefined", "binding deleted");
  const shape = await host.onHandler(
    "function(){ return Object.keys(this).map((k) => k + ':' + typeof this[k]).join(',') + ' ' + Object.isFrozen(this); }",
  );
  assert.equal(shape, "receive:function,l3port:function,l3State:function,stop:function true");
  assert.equal(await host.onHandler("function(){ return this.l3State(); }"), "none");
  const hello = await host.until(() => host.messages().find((m) => m.op === "hello"), "hello");
  assert.equal(host.messages()[0]!.op, "hello", "hello comes first");
  assert.deepEqual(Object.keys(hello).sort(), ["id", "nonce", "op", "p"]);
  assert.equal(hello.p.steamBuild, "11272995");
  assert.equal(hello.p.bundler, "vite");
  assert.deepEqual(hello.p.contract, { ok: false, missing: [], arity: [{ method: "Apps.GetPlaytime", expected: 1, actual: 3 }] });
  await host.send({ id: hello.id, ok: true, v: { hostVersion: "0.1.0", api: "1.1.0" } });
  const ctx = new Set(host.called.filter((c) => c.name === host.binding).map((c) => c.executionContextId));
  assert.equal(ctx.size, 1, "one execution context");
  assert.deepEqual(pageErrors, []);
});

test("an evaluation by value of the unreplaced bundle is harmless", async () => {
  const before = host.called.length;
  const r = await host.cdp.send("Runtime.evaluate", { expression: SHIM, returnByValue: true });
  assert.equal(r.exceptionDetails, undefined);
  assert.deepEqual((r.result as { value: unknown }).value, { receive: {}, l3port: {}, l3State: {}, stop: {} }, "the inert handler, by value (CDP writes functions as {})");
  await page.waitForTimeout(100);
  assert.equal(host.called.length, before, "placeholders left in: nothing sent");
  assert.equal(code(await host.ask("shim.call", { id: 1, method: "System.GetOSType", args: [] })) ?? "ok", "ok", "live shim untouched");
});

test("shim.call over CDP: results and every error class", async () => {
  assert.deepEqual(await host.ask("shim.call", { id: 10, method: "System.GetOSType", args: [] }), { id: 10, ok: true, v: 1 });
  const ach = await host.ask("shim.call", { id: 11, method: "Apps.GetMyAchievementsForApp", args: [570] });
  assert.deepEqual(ach.v, { appid: 570, nAchieved: 3, nTotal: 10, rgAchievements: [{ strID: "A1", bAchieved: true }] });
  assert.deepEqual((await host.ask("shim.call", { id: 12, method: "UI.GetUIMode", args: [] })).v, 4);
  const big = (await host.ask("shim.call", { id: 17, method: "Apps.GetMyAchievementsForApp", args: [1] })).v as { rgAchievements: { strID: string }[] };
  assert.equal(big.rgAchievements.length, 6000);
  assert.equal(big.rgAchievements[5999]!.strID, "ACH_5999");
  assert.equal(code(await host.ask("shim.call", { id: 13, method: "Apps.GetLaunchOptionsForApp", args: [570] })), "EPERM");
  assert.equal(code(await host.ask("shim.call", { id: 14, method: "System.GetOSType", args: [1] })), "EINVAL");
  assert.equal(code(await host.ask("shim.call", { id: 15, method: "Apps.GetSoundtrackDetails", args: [13] })), "EINTERNAL");
  const t0 = Date.now();
  assert.equal(code(await host.ask("shim.call", { id: 16, method: "Apps.GetSoundtrackDetails", args: [999] }, 9000)), "ETIMEDOUT");
  assert.ok(Date.now() - t0 >= 4900, "after 5 s");
});

test("shim.store over CDP", async () => {
  await host.fake("setRunning([570])");
  assert.deepEqual((await host.ask("shim.store", { id: 20, store: "SteamUIStore", path: "m_runningAppIDs" })).v, [570]);
  assert.equal(code(await host.ask("shim.store", { id: 21, store: "securitystore", path: "m_strSecret" })), "EPERM");
  assert.equal(code(await host.ask("shim.store", { id: 22, store: "SteamUIStore", path: "__proto__" })), "EINVAL");
  await host.fake("setRunning([])");
});

test("shim.internal over CDP: launch options read and write, nothing else", async () => {
  assert.deepEqual((await host.ask("shim.internal", { id: 30, op: "launchOptions.get", appid: 570 })).v, { text: "-novid %command%" });
  assert.equal(await host.fake("registrations()"), 3, "details unregistered");
  assert.deepEqual(await host.ask("shim.internal", { id: 31, op: "launchOptions.set", appid: 570, text: "PROTON_LOG=1 %command%" }), { id: 31, ok: true, v: {} });
  assert.equal(await host.fake("launchOptions(570)"), "PROTON_LOG=1 %command%");
  assert.deepEqual((await host.ask("shim.internal", { id: 32, op: "launchOptions.get", appid: 570 })).v, { text: "PROTON_LOG=1 %command%" }, "read back");
  await host.fake(`detailsMode("never")`);
  assert.equal(code(await host.ask("shim.internal", { id: 33, op: "launchOptions.get", appid: 620 })), "ETIMEDOUT");
  await host.fake(`detailsMode("async")`);
  assert.equal(await host.fake("registrations()"), 3);
  // The old read-only extension ops (persona, library) are gone.
  assert.equal(code(await host.ask("shim.internal", { id: 34, op: "user.current" })), "EINVAL");
  assert.equal(code(await host.ask("shim.internal", { id: 35, op: "apps.list", installedOnly: true })), "EINVAL");
});

test("events over CDP: lifetime, shortcuts, the main window's route, own route, suspend and resume", async () => {
  const n = host.events().length;
  await host.fake("lifetime(620, 1, true)");
  await host.fake("lifetime(620, 1, false)");
  await host.fake("shortcut(3000000001, true)");
  await host.until(() => (host.events().length >= n + 3 ? true : undefined), "shortcut start");
  await host.fake(`route("/routes/library/app/413150")`);
  await host.until(() => host.events("gamePage.opened").find((m) => (m.p.payload as { appid: number }).appid === 413150), "route event");
  await host.fake(`route("/routes/library/home")`);
  await host.fake(`ownRoute("/routes/library/app/570")`);
  await host.until(() => host.events("gamePage.opened").find((m) => (m.p.payload as { appid: number }).appid === 570), "own route event");
  await host.fake(`ownRoute("/routes/library/home")`);
  await host.fake("suspend()");
  await host.fake("resume()");
  await host.fake("shortcut(3000000001, false)");
  await host.until(() => (host.events().length >= n + 10 ? true : undefined), "all events");
  await page.waitForTimeout(300);
  assert.deepEqual(host.events().slice(n).map((m) => [m.p.name, m.p.payload]), [
    ["app.started", { appid: 620 }],
    ["app.stopped", { appid: 620 }],
    ["app.started", { appid: 3000000001 }],
    ["gamePage.opened", { appid: 413150 }],
    ["gamePage.closed", { appid: 413150 }],
    ["gamePage.opened", { appid: 570 }],
    ["gamePage.closed", { appid: 570 }],
    ["steam.suspend", {}],
    ["steam.resume", {}],
    ["app.stopped", { appid: 3000000001 }],
  ]);
});

test("shim-l3 gets the port through the handler, once, and talks through the same binding", async () => {
  // A stand-in for shim-l3.js: it evaluates to its start function, which hostd calls on the
  // shim's handler with the boot object.
  const start = await host.evaluate(
    `(function start(port, boot) {
      const got = [];
      const state = { got, boot, ok: port !== null && typeof port === "object", get closed() { return port.isClosed(); } };
      if (state.ok) { port.onMessage((m) => got.push(m)); state.health = port.send("l3.health", { point: "resolver", ok: true }); start.state = state; }
      return state.ok ? "started" : "inert: no port";
    })`,
    false,
  );
  // The handler is the only way to the port: page code dispatching events gets nothing.
  await host.evaluate(`window.dispatchEvent(new CustomEvent("bathysphere-shim", { detail: { v: 1, kind: "attach", accept() { throw new Error("handed out"); } } }))`);
  const startId = start.objectId as string;
  assert.equal(await host.onHandler(L3_START, [{ objectId: startId }, { value: { clstamp: "11272995" } }]), "started");
  assert.equal(await host.onHandler("function(){ return this.l3State(); }"), "attached");
  assert.equal(await host.onHandler(L3_START, [{ objectId: startId }, { value: {} }]), "inert: no port", "once per injection");
  const read = async (expr: string): Promise<unknown> =>
    ((await host.cdp.send("Runtime.callFunctionOn", { objectId: startId, functionDeclaration: `function(){ return ${expr}; }`, returnByValue: true })).result as { value: unknown }).value;
  const health = await host.until(() => host.messages().find((m) => m.op === "l3.health"), "l3.health");
  assert.deepEqual(health, { nonce: host.nonce, op: "l3.health", p: { point: "resolver", ok: true } });
  assert.equal(await read("this.state.closed"), false);
  await host.send({ ev: "l3.mounts", p: { points: [] } });
  await host.send({ ev: "shim.call", p: { id: 40, method: "System.GetOSType", args: [] } });
  await host.until(() => host.messages().find((m) => m.op === "shim.result" && m.p.id === 40), "shim.call answered");
  assert.deepEqual(await read("JSON.stringify(this.state.got)"), JSON.stringify([{ ev: "l3.mounts", p: { points: [] } }]));
  (globalThis as { __l3?: string }).__l3 = startId;
});

test("re-injection with a new binding and nonce: the old instance is gone, the new one runs alone", async () => {
  const old = { binding: host.binding, nonce: host.nonce, objectId: host.objectId };
  const regs = await host.fake("registrations()");
  assert.equal(regs, 3);
  await host.inject();
  assert.notEqual(host.binding, old.binding);
  assert.equal(await host.fake("registrations()"), 3, "old registrations removed, new ones added");
  assert.equal(await host.value<string>(`typeof window[${JSON.stringify(host.binding)}]`), "undefined");
  await host.until(() => host.messages().find((m) => m.op === "hello"), "second hello");
  const l3 = (globalThis as { __l3?: string }).__l3!;
  const closed = (await host.cdp.send("Runtime.callFunctionOn", { objectId: l3, functionDeclaration: "function(){ return this.state.closed; }", returnByValue: true })).result as { value: boolean };
  assert.equal(closed.value, true, "the old shim-l3 port closed (hostd stopped the old instance)");
  assert.equal(await host.onHandler("function(){ return this.l3State(); }", [], old.objectId), "stopped");
  // The old handler answers nothing.
  const before = host.called.length;
  await host.send({ ev: "shim.call", p: { id: 50, method: "System.GetOSType", args: [] } }, old.objectId);
  await page.waitForTimeout(200);
  assert.equal(host.called.length, before);
  // Events from the new instance only, once.
  await host.fake("lifetime(570, 3, true)");
  await host.until(() => host.events("app.started").find((m) => (m.p.payload as { appid: number }).appid === 570), "app.started 570");
  await page.waitForTimeout(100);
  assert.equal(host.messages(old.nonce, old.binding).filter((m) => m.op === "shim.event" && (m.p.payload as { appid?: number }).appid === 570 && m.p.name === "app.started").length, 0);
  assert.equal(host.events("app.started").filter((m) => (m.p.payload as { appid: number }).appid === 570).length, 1);
  assert.deepEqual(await host.ask("shim.call", { id: 51, method: "System.GetOSType", args: [] }), { id: 51, ok: true, v: 1 });
  await host.fake("lifetime(570, 3, false)");
});

test("the same injection evaluated twice is inert; the live instance keeps running", async () => {
  const hellos = host.messages().filter((m) => m.op === "hello").length;
  const first = host.objectId;
  // The same source evaluated again, no new binding (hostd never does this; it draws new values).
  await host.inject({ binding: host.binding, nonce: host.nonce }, { evaluateOnly: true });
  const same = await host.cdp.send("Runtime.callFunctionOn", {
    objectId: host.objectId,
    functionDeclaration: "function(o){ return this === o; }",
    arguments: [{ objectId: first }],
    returnByValue: true,
  });
  assert.equal((same.result as { value: boolean }).value, false, "the live handler is never handed out");
  await page.waitForTimeout(100);
  assert.equal(host.messages().filter((m) => m.op === "hello").length, hellos, "no second hello");
  assert.equal(await host.fake("registrations()"), 3);
  // The live instance still answers through the objectId hostd kept.
  host.objectId = first;
  assert.deepEqual(await host.ask("shim.call", { id: 55, method: "System.GetOSType", args: [] }), { id: 55, ok: true, v: 1 });
});

test("after a reload the objectId is dead and a fresh injection works", async () => {
  const dead = host.objectId;
  await page.reload();
  await host.value<boolean>(`!!window.__fakeSteam`);
  const r = await host.cdp.send("Runtime.callFunctionOn", { objectId: dead, functionDeclaration: RECEIVE, arguments: [{ value: "{}" }] }).catch((e: Error) => ({ error: String(e) }));
  assert.ok("error" in r || "exceptionDetails" in r, "the old handler is unreachable");
  await host.inject();
  await host.until(() => host.messages().find((m) => m.op === "hello"), "hello after reload");
  assert.deepEqual(await host.ask("shim.call", { id: 60, method: "System.GetOSType", args: [] }), { id: 60, ok: true, v: 1 });
  assert.equal(await host.fake("registrations()"), 3);
  await page.screenshot({ path: join(PKG, ".test-out/fake-shared-js-context.png") });
  // Every payload the shim sent, for decoding with bathys-proto (scripts/proto-check is not part
  // of this package's tests; see README).
  writeFileSync(join(PKG, ".test-out/binding-payloads.jsonl"), host.called.map((c) => JSON.stringify({ name: c.name, payload: c.payload })).join("\n") + "\n");
  assert.deepEqual(pageErrors, []);
});
