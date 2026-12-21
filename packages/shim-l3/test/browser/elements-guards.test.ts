// SPDX-License-Identifier: GPL-2.0-or-later
// The element look's guards and edges in Steam (SPEC §6.8, §6.9) on the fake webpack-era page, as
// elements.test.ts sets it up: an error in a modal or a slot, the modal's host bar first, host
// scans that skip a plugin's elements, refs while a host dialog is open or after a stale key,
// layout and media refreshes bounded, a component's box, one ui.event per DOM event, the
// host-written Button, an uncontrolled TextField, boxes not sent again, a view that switches
// targets, and what modals, refs and Steam's components do in them.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import type { Browser, BrowserContext, Page } from "playwright";
import { CLSTAMP, MOUNTS, openFakeSteam, PLUGIN, QAM_ENTRY, QAM_KEY } from "./fakepage";
import type { Hostd } from "./hostd";
import { testPack } from "./packs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const SHOTS = join(dirname(fileURLToPath(import.meta.url)), "..", ".test-out");

const playwright = require("playwright") as typeof import("playwright");
const SCOPE = `[data-bs-plugin="${PLUGIN}"]`;
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
const sleep = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms));

let browser: Browser;
let context: BrowserContext;
let page: Page;
let host: Hostd;
const pageErrors: string[] = [];

before(async () => {
  browser = await playwright.chromium.launch();
  context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  await context.route((u) => u.hostname !== "steamloopback.host", (r) => r.fulfill({ body: Buffer.from(PNG, "base64"), headers: { "content-type": "image/png" } }));
});
after(async () => {
  await browser?.close();
});

type Node = Record<string, unknown>;
const tree = (...extra: Node[]): Node => ({ type: "elements", children: [{ key: "hello", tag: "div", children: [{ key: "ht", text: "Save the note" }] }, ...extra] });
const at = { plugin: PLUGIN, surface: "gamePageSection", id: "notes", inst: 7 };
const events = (handler: string): Record<string, unknown>[] => host.ops("ui.event").filter((m) => m.p["handler"] === handler).map((m) => m.p);
const buttons = (...ks: string[]): Node => ({
  key: "box",
  tag: "Focusable",
  props: { "flow-children": "row" },
  children: ks.map((k, i) => ({ key: k, tag: "DialogButton", ref: true, props: { onClick: `h:${4 + i}` }, children: [{ key: `${k}t`, text: k }] })),
});

/** The fake page with shim-l3 and the test pack; `open` answers surface.open with a tree. */
async function start(open: (m: { p: Record<string, unknown> }) => unknown = () => tree()): Promise<void> {
  await page?.close().catch(() => undefined);
  pageErrors.length = 0;
  const o = await openFakeSteam(context, "/routes/library/home", pageErrors);
  page = o.page;
  host = o.host;
  let rev = 1;
  host.answers.set("surface.open", (m) => ({ inst: m.p["surface"] === "quickAccessTab" ? 8 : 7, tree: open(m), rev: rev++ }));
  host.answers.set("media.get", () => ({ mime: "image/png", data: PNG }));
  await host.injectShim();
  await host.until(() => host.ops("hello").length > 0, "hello");
  assert.match(await host.injectL3({ clstamp: CLSTAMP, bundler: "webpack", pack: testPack("webpack") }), /started/);
  await host.push("l3.mounts", MOUNTS);
  await host.until(() => host.lastHealth("elements"), "elements health");
}

async function section(): Promise<void> {
  await host.fake(`navigate("/routes/library/app/570")`);
  await host.until(() => host.value<boolean>(`!!document.querySelector('${SCOPE}')?.textContent.includes("Save the note")`), "the section");
}

const confirm = (body: Node[], props: Node = {}): Node => ({ type: "elements", children: [{ key: "cm", tag: "ConfirmModal", props: { strTitle: "T", ...props }, children: body }] });

test("an error in an element-tree modal closes it at once through hostd; one in a slot draws nothing of it, the rest stays", async () => {
  await start(() =>
    tree({
      key: "bi",
      tag: "ButtonItem",
      props: { onClick: "h:1" },
      children: [{ key: "bit", text: "Save" }, { key: "bi.l", slot: "label", children: [{ key: "ok", tag: "span", children: [{ key: "okt", text: "label" }] }] }],
    }),
  );
  await section();
  await host.push("modal.open", { ...at, pluginName: "Notes", modalId: "m:1", tree: confirm([{ key: "p", tag: "p", children: [{ key: "pt", text: "fine" }] }]), rev: 3 });
  await host.until(() => host.value<boolean>(`!!document.querySelector('.fake-modal-dialog ${SCOPE}')?.textContent.includes("fine")`), "the modal");
  // a void element's children are not drawn (React throws for them; hostd drops them first)
  await host.push("surface.tree", { plugin: PLUGIN, surface: "modal", id: "m:1", tree: confirm([{ key: "p", tag: "br", children: [{ key: "pt", text: "boom" }] }, { key: "q", tag: "p", children: [{ key: "qt", text: "still" }] }]), rev: 4 });
  await host.until(() => host.value<boolean>(`!!document.querySelector('.fake-modal-dialog ${SCOPE}')?.textContent.includes("still")`), "the void element drawn without its children");
  assert.equal(host.ops("surface.close").length, 0);
  // a textarea's texts are joined (React takes one child); then a Steam component throws: the modal closes
  await host.push("surface.tree", { plugin: PLUGIN, surface: "modal", id: "m:1", tree: confirm([{ key: "p", tag: "textarea", children: [{ key: "pt", text: "a" }, { key: "pu", text: "b" }] }]), rev: 5 });
  await host.until(() => host.value<boolean>(`document.querySelector('.fake-modal-dialog ${SCOPE} textarea')?.value === "ab"`), "the textarea's text joined");
  await host.push("surface.tree", { plugin: PLUGIN, surface: "modal", id: "m:1", tree: confirm([{ key: "f", tag: "Field", props: { label: "throw" } }]), rev: 6 });
  await host.until(() => host.ops("surface.close").some((m) => m.p["id"] === "m:1"), "closed through hostd");
  assert.deepEqual(host.ops("surface.close").find((m) => m.p["id"] === "m:1")!.p, { plugin: PLUGIN, surface: "modal", id: "m:1" });
  assert.equal(await host.value<boolean>(`!!document.querySelector('.fake-modal-layer ${SCOPE}')`), false);
  // a slot (Steam may draw one in a root of its own): its own boundary
  const bad = tree({
    key: "bi",
    tag: "ButtonItem",
    props: { onClick: "h:1" },
    children: [{ key: "bit", text: "Save" }, { key: "bi.l", slot: "label", children: [{ key: "x", tag: "Field", props: { label: "throw" } }] }],
  });
  await host.push("surface.tree", { ...at, tree: bad, rev: 6 });
  await sleep(300);
  const r = await host.value<Record<string, unknown>>(`(() => ({ save: !!document.querySelector('${SCOPE} [data-label="button:Save"]'), label: document.querySelector('${SCOPE} [data-bathysphere-l3-mount] [data-bs-plugin]')?.textContent }))()`);
  assert.deepEqual(r, { save: true, label: "" });
  assert.equal((host.lastHealth("gamePage") ?? {})["ok"], true);
  assert.deepEqual(pageErrors, []);
});

test("the modal's host bar comes first, before a ConfirmModal's title, which cannot push it out of view", async () => {
  await start();
  await section();
  const tall = {
    key: "s",
    slot: "strTitle",
    children: [
      { key: "fb", tag: "div", children: [{ key: "fbt", text: "Steam" }] },
      { key: "tall", tag: "div", props: { style: { height: "1400px" } }, children: [{ key: "tt", text: "Steam Guard" }] },
    ],
  };
  const t = { type: "elements", children: [{ key: "cm", tag: "ConfirmModal", props: { strDescription: "Sign in again" }, children: [tall, { key: "pw", tag: "TextField", props: { label: "Password" } }] }] };
  await host.push("modal.open", { ...at, pluginName: "Notes", modalId: "m:2", tree: t, rev: 3 });
  await host.until(() => host.value<boolean>(`!!document.querySelector('.fake-modal-dialog .bathysphere-l3-modal-bar')`), "the modal");
  const r = await host.value<Record<string, unknown>>(`(() => {
    const d = document.querySelector(".fake-modal-dialog");
    const bar = d.querySelector(".bathysphere-l3-modal-bar");
    const first = [...d.querySelectorAll("[data-bs-plugin], .bathysphere-l3-modal-bar, .DialogBodyText")][0];
    const b = bar.getBoundingClientRect();
    return { first: first === bar, top: b.top >= 0 && b.bottom <= innerHeight, name: bar.textContent };
  })()`);
  assert.deepEqual(r, { first: true, top: true, name: "Notes" });
  assert.deepEqual(pageErrors, []);
});

test("host scans of Steam's page skip a plugin's elements: theme colours, and the game page's container class", async () => {
  const decoys = Array.from({ length: 70 }, (_, i) => ({ key: `d${i}`, tag: "i", props: { class: "_fakeAppDetailsContainer" } }));
  await start((m) =>
    m.p["surface"] === "quickAccessTab"
      ? { type: "panel", children: [{ type: "button", id: "b", label: "B", onClick: "h:1" }] }
      : tree(
          { key: "st", tag: "style", children: [{ key: "stt", text: `@scope (${SCOPE}) { :scope .DialogButton { background-color: rgb(250, 1, 2) !important; } :scope .gpfocus { outline: 2px solid rgb(1, 250, 2) !important; } }` }] },
          { key: "db", tag: "div", props: { class: "DialogButton gpfocus" }, children: [{ key: "dbt", text: "x" }] },
          ...decoys,
        ),
  );
  await section();
  // a §6 surface made now takes its tokens from Steam's own elements
  await host.until(async () => (await host.fake("qam(true)"), host.lastHealth("quickAccessTab")), "qam health");
  await host.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await host.until(() => host.value<boolean>(`!!document.querySelector(".bathysphere-l3-qam-list")`), "the list");
  await host.fake(`focusLabel(${JSON.stringify(QAM_ENTRY)})`);
  await host.fake(`press("A")`);
  await host.until(() => host.value<boolean>(`!!document.querySelector(".qam-panel .bs-root")`), "the §6 panel");
  const styles = await host.value<string>(`[...document.querySelectorAll(".bs-root")].map((e) => e.getAttribute("style")).join(" ")`);
  assert.doesNotMatch(styles, /250, 1, 2|1, 250, 2/);
  // the plugin's elements with the game page's container class (before the anchor, more than the scan's 64) do not
  // hide Steam's own when the page moves to another game (the point fails without an anchor after 3 s)
  await host.fake(`qam(false)`);
  await host.fake(`navigate("/routes/library/app/730")`);
  await sleep(3500);
  assert.equal((host.lastHealth("gamePage") ?? {})["ok"], true, JSON.stringify(host.health("gamePage")));
  await host.until(() => host.value<boolean>(`!!document.querySelector('${SCOPE}')`), "the section on the next game's page");
  assert.deepEqual(pageErrors, []);
});

test("refs: no focus or scroll while a host dialog of the instance is open; no focus without an activation after a stale key", async () => {
  await start(() => tree(buttons("First", "Second")));
  await section();
  // a key elsewhere, then the pointer moves Steam's focus into the mount: no user move of its focus
  await host.fake(`focusLabel("play")`);
  await page.keyboard.press("Shift");
  await page.click(`${SCOPE} [data-label="button:First"]`);
  await host.until(async () => (await host.fake("focused()")) === "button:First", "the click");
  await host.push("ref", { ...at, key: "Second", op: "focus", noActivation: true });
  await sleep(200);
  assert.equal(await host.fake("focused()"), "button:First");
  // nor a key long before a focus that no key moved (here the page's own)
  await host.fake(`focusLabel("play")`);
  await page.keyboard.press("Shift");
  await sleep(1100);
  await host.fake(`focusLabel("button:First")`);
  await host.push("ref", { ...at, key: "Second", op: "focus", noActivation: true });
  await sleep(200);
  assert.equal(await host.fake("focused()"), "button:First");
  // a host dialog over the instance keeps Steam's focus and its scroll
  await host.push("dialog.open", { dialogId: "d:1", plugin: PLUGIN, pluginName: "Notes", kind: "confirm", title: "Open?", body: "example.com", ok: "Open", cancel: "Close" });
  const dialog = await host.until(async () => {
    const f = String(await host.fake("focused()"));
    return f !== "button:First" ? f : undefined;
  }, "focus in the dialog");
  await host.push("ref", { ...at, key: "Second", op: "focus" });
  await host.push("ref", { ...at, key: "Second", op: "scrollIntoView" });
  await sleep(200);
  assert.equal(await host.fake("focused()"), dialog);
  // A on its first focus, OK (§5.3)
  await host.fake(`press("A")`);
  assert.deepEqual((await host.until(() => host.ops("dialog.answer")[0], "dialog.answer")).p, { dialogId: "d:1", value: true });
  assert.equal(events("h:5").length, 0);
  assert.deepEqual(pageErrors, []);
});

test("a mount's paint budget turns off what goes over before it is shown, and hostd hears of it as ui.paint", async () => {
  const blends = Array.from({ length: 5 }, (_, i) => ({ key: `bl${i}`, tag: "div", props: { style: { "backdrop-filter": "blur(2px)", height: "4px" } } }));
  await start(() => tree(...blends));
  await section();
  const p = await host.until(() => host.ops("ui.paint").map((m) => m.p).find((x) => (x["drops"] as unknown[]).length), "ui.paint with drops");
  assert.deepEqual(p, { ...at, drops: [{ kind: "blend", n: 1 }] });
  const off = await host.value<string[]>(`[...document.querySelectorAll('${SCOPE} div')].map((d) => d.style.getPropertyValue("backdrop-filter") + "/" + d.style.getPropertyPriority("backdrop-filter"))`);
  assert.deepEqual(off.slice(-5), ["blur(2px)/", "blur(2px)/", "blur(2px)/", "blur(2px)/", "none/important"]);
  assert.deepEqual(pageErrors, []);
});

test("a tree's own style element is in the paint budget's sheets: what its @keyframes reach counts before it shows", async () => {
  const kids = Array.from({ length: 10 }, (_, i) => ({ key: `k${i}`, tag: "div", props: { class: "pulse", style: { height: "4px" } } }));
  const css = `@keyframes kk { 0%, 99% { backdrop-filter: none } 100% { backdrop-filter: blur(20px) } } @scope (${SCOPE}) { :scope .pulse { animation: kk 30s infinite } }`;
  await start(() => tree({ key: "st", tag: "style", children: [{ key: "stt", text: css }] }, ...kids));
  await section();
  const p = await host.until(() => host.ops("ui.paint").map((m) => m.p).find((x) => (x["drops"] as unknown[]).length), "ui.paint with drops");
  assert.deepEqual(p["drops"], [{ kind: "blend", n: 6 }]);
  assert.deepEqual(pageErrors, []);
});

/** Frames of `ms`: every one, or only while the mount is shown (what the plugin draws costs them). */
const slowFrames = (frames: number, ms: number, onlyShown = false): Promise<unknown> =>
  host.value(`(() => { let n = ${frames}; const m = document.querySelector('${SCOPE}').closest("[data-bathysphere-l3-mount]");
    const spin = () => { if (!${onlyShown} || getComputedStyle(m).contentVisibility !== "hidden") { const t = performance.now(); while (performance.now() - t < ${ms}); } if (--n > 0) requestAnimationFrame(spin); };
    requestAnimationFrame(spin); return true; })()`);
const paints = (): Record<string, unknown>[] => host.ops("ui.paint").map((m) => m.p);
/** The backstop acting, as a device tuning will have it (it only reports until then): trials, strikes, the look off. */
const acting = (): Promise<unknown> => host.value("globalThis.__bsBackstop = true");

test("the frame backstop: a hitch, or Steam's own slow frames (as slow with the mount hidden), are nothing; the trial keeps the mount's size", async () => {
  await start();
  await section();
  await acting();
  await host.push("surface.tree", { ...at, tree: tree({ key: "a", tag: "p", children: [{ key: "at", text: "one hitch" }] }), rev: 2 });
  await slowFrames(1, 150);
  await sleep(800);
  assert.deepEqual(paints(), [], "one 150 ms frame does not trip it");
  await host.push("surface.tree", { ...at, tree: tree({ key: "a", tag: "p", children: [{ key: "at", text: "steam" }] }), rev: 3 });
  await host.value(`(() => { window.__hs = []; const m = document.querySelector('${SCOPE}').closest("[data-bathysphere-l3-mount]"); let k = 40;
    const f = () => { __hs.push(m.offsetHeight + "/" + getComputedStyle(m).contentVisibility); if (--k > 0) requestAnimationFrame(f); }; requestAnimationFrame(f); return true; })()`);
  // 10 frames to suspect, 10 hidden to try: about 3 s of 150 ms frames, then the watch goes on
  await slowFrames(22, 150);
  await sleep(4500);
  assert.deepEqual(paints(), [], "frames as slow with the mount hidden are Steam's own");
  assert.ok(await host.value<boolean>(`document.querySelector('${SCOPE}').textContent.includes("steam") && getComputedStyle(document.querySelector('${SCOPE}').closest("[data-bathysphere-l3-mount]")).contentVisibility !== "hidden"`));
  const hs = await host.value<string[]>("window.__hs");
  assert.ok(hs.some((x) => x.endsWith("/hidden")), `a trial ran: ${hs.join(" ")}`);
  assert.equal(new Set(hs.map((x) => x.split("/")[0])).size, 1, `the height stayed: ${hs.join(" ")}`);
  assert.deepEqual(pageErrors, []);
});

test("the frame backstop: a plugin's steady cost under 100 ms a frame is reported once; until it is tuned on a device every instance draws on", async () => {
  await start();
  await section();
  await host.push("modal.open", { ...at, pluginName: "Notes", modalId: "m:9", tree: confirm([{ key: "mp", tag: "p", children: [{ key: "mpt", text: "in a modal" }] }]), rev: 2 });
  await host.until(() => host.value<boolean>(`!!document.querySelector('.fake-modal-dialog ${SCOPE}')?.textContent.includes("in a modal")`), "the modal");
  await host.push("surface.tree", { ...at, tree: tree({ key: "b", tag: "p", children: [{ key: "bt", text: "costly" }] }), rev: 3 });
  // whether the section is ever hidden (a trial): not while the backstop only reports
  await host.value(`(() => { window.__hid = false; const m = document.querySelector('${SCOPE}').closest("[data-bathysphere-l3-mount]");
    const f = () => { if (getComputedStyle(m).contentVisibility === "hidden") window.__hid = true; requestAnimationFrame(f); }; requestAnimationFrame(f); return true; })()`);
  // 99 ms a frame, never one over 100 ms: caught by the 10-frame mean
  await slowFrames(45, 99, true);
  const p = await host.until(() => paints().find((x) => typeof x["slowMs"] === "number"), "ui.paint with slowMs");
  // the first 10-frame mean over 60 ms (a few fast frames in it, while the backstop only reports)
  assert.ok((p["slowMs"] as number) > 60 && (p["slowMs"] as number) < 1000, JSON.stringify(p));
  assert.deepEqual({ ...p, slowMs: 0 }, { ...at, drops: [], slowMs: 0 });
  await sleep(300);
  assert.ok(await host.value<boolean>(`document.querySelector('${SCOPE}')?.textContent.includes("costly")`), "the section draws on");
  assert.ok(await host.value<boolean>(`document.querySelector('.fake-modal-dialog ${SCOPE}')?.textContent.includes("in a modal")`), "so does the modal");
  // reported once: the plugin is sampled no more in this window, its later draws neither
  await host.push("surface.tree", { ...at, tree: tree(), rev: 4 });
  await slowFrames(30, 150, true);
  await sleep(500);
  assert.equal(paints().length, 1);
  assert.equal(await host.value<boolean>("window.__hid"), false, "no trial: nothing was hidden");
  assert.deepEqual(pageErrors, []);
});

test("the frame backstop samples while a mount is shown: a cost that starts long after the last draw is reported", async () => {
  await start();
  await section();
  // about 90 frames since the last draw (an animation's delay, say): probing by then
  await sleep(1500);
  await slowFrames(60, 99, true);
  const p = await host.until(() => paints().find((x) => typeof x["slowMs"] === "number"), "ui.paint with slowMs");
  // the first 10-frame mean over 60 ms (a few fast frames in it, while the backstop only reports)
  assert.ok((p["slowMs"] as number) > 60 && (p["slowMs"] as number) < 1000, JSON.stringify(p));
  assert.deepEqual(pageErrors, []);
});

test("the frame backstop: after a trial finds Steam's own slow frames, a cost on top of them is still tried", async () => {
  await start();
  await section();
  await acting();
  // Steam's: 70 ms frames whether the mount shows or not (a trial, then the calm); then the plugin's: 300 ms while it shows
  await host.value(`(() => { let n = 52; const m = document.querySelector('${SCOPE}').closest("[data-bathysphere-l3-mount]");
    const spin = () => { const ms = n > 27 || getComputedStyle(m).contentVisibility === "hidden" ? 70 : 300; const t = performance.now(); while (performance.now() - t < ms); if (--n > 0) requestAnimationFrame(spin); };
    requestAnimationFrame(spin); return true; })()`);
  const p = await host.until(() => paints().find((x) => typeof x["slowMs"] === "number"), "ui.paint with slowMs", 10_000);
  assert.ok((p["slowMs"] as number) >= 250 && (p["slowMs"] as number) < 1000, JSON.stringify(p));
  assert.deepEqual(pageErrors, []);
});

test("the frame backstop costs no frame when nothing is slow: once 60 frames are fast, a probe a second", async () => {
  await start();
  await section();
  await sleep(2000);
  const calls = await host.value<number>(`(async () => { let n = 0; const o = window.requestAnimationFrame;
    window.requestAnimationFrame = function (f) { n++; return o.call(window, f); };
    await new Promise((r) => setTimeout(r, 2000)); window.requestAnimationFrame = o; return n; })()`);
  // every frame would be about 120; a probe a second is 4, and the points' own polls a few
  assert.ok(calls < 30, `${calls} frame callbacks in 2 s`);
  assert.deepEqual(pageErrors, []);
});

test("the frame backstop: a cost that comes back between trials turns the look off (3 strikes within 30 s)", async () => {
  await start();
  await section();
  await acting();
  // a 1.1 s stall every 25th frame the mount shows (a step animation relaying out a long page, say)
  await host.value(`(() => { let n = 150, k = 0; const m = document.querySelector('${SCOPE}').closest("[data-bathysphere-l3-mount]");
    const spin = () => { if (getComputedStyle(m).contentVisibility !== "hidden" && ++k % 25 === 0) { const t = performance.now(); while (performance.now() - t < 1100); } if (--n > 0) requestAnimationFrame(spin); };
    requestAnimationFrame(spin); return true; })()`);
  const p = await host.until(() => paints().find((x) => typeof x["slowMs"] === "number"), "ui.paint with slowMs", 15_000);
  assert.ok((p["slowMs"] as number) >= 1000, JSON.stringify(p));
  assert.deepEqual(pageErrors, []);
});

test("the frame backstop: on a slow machine (Steam's own frames slow) one trial, then none while they stay slow", async () => {
  await start();
  await section();
  await acting();
  await host.value(`(() => { window.__trials = 0; let was = false, n = 125; const m = document.querySelector('${SCOPE}').closest("[data-bathysphere-l3-mount]");
    const spin = () => { const h = getComputedStyle(m).contentVisibility === "hidden"; if (h && !was) __trials++; was = h; const t = performance.now(); while (performance.now() - t < 100); if (--n > 0) requestAnimationFrame(spin); };
    requestAnimationFrame(spin); return true; })()`);
  await sleep(14_000);
  assert.equal(await host.value<number>("window.__trials"), 1);
  assert.deepEqual(paints(), []);
  assert.deepEqual(pageErrors, []);
});

test("the frame backstop's trial gives the focus back, holds trees until it ends, and ends when its window is hidden", async () => {
  const field = { key: "in", tag: "input", props: {} };
  await start(() => tree(field));
  await section();
  await acting();
  const hidden = (): Promise<boolean> => host.value<boolean>(`getComputedStyle(document.querySelector('${SCOPE}').closest("[data-bathysphere-l3-mount]")).contentVisibility === "hidden"`);
  const has = (s: string): Promise<boolean> => host.value<boolean>(`document.querySelector('${SCOPE}').textContent.includes(${JSON.stringify(s)})`);
  await host.value(`document.querySelector('${SCOPE} input').focus()`);
  // Steam's own slow frames: a trial hides the mount for 10 of them
  await slowFrames(22, 150);
  await host.until(hidden, "a trial");
  await host.push("surface.tree", { ...at, tree: tree(field, { key: "n", tag: "p", children: [{ key: "nt", text: "held" }] }), rev: 2 });
  await sleep(300);
  assert.ok(await hidden(), "still in the trial");
  assert.equal(await has("held"), false, "the tree waits");
  await host.until(async () => !(await hidden()), "the trial's end");
  await host.until(() => has("held"), "the tree drawn after it");
  assert.ok(await host.value<boolean>(`document.activeElement === document.querySelector('${SCOPE} input')`), "the focus given back");
  // fast frames first (Steam's slowness gone), then slow ones again: another trial
  await sleep(1500);
  await slowFrames(22, 150);
  await host.until(hidden, "another trial");
  const after = await host.value<boolean>(`(() => { Object.defineProperty(document, "hidden", { configurable: true, get: () => true }); document.dispatchEvent(new Event("visibilitychange"));
    return getComputedStyle(document.querySelector('${SCOPE}').closest("[data-bathysphere-l3-mount]")).contentVisibility === "hidden"; })()`);
  assert.equal(after, false, "the window hidden: the trial ends at once");
  assert.deepEqual(pageErrors, []);
});

test("the frame backstop samples again when its window shows again, without a draw", async () => {
  await start();
  await section();
  await host.value(`(() => { window.__hidden = true; Object.defineProperty(document, "hidden", { configurable: true, get: () => window.__hidden }); document.dispatchEvent(new Event("visibilitychange")); return true; })()`);
  await sleep(500);
  await host.value(`(() => { window.__hidden = false; document.dispatchEvent(new Event("visibilitychange")); return true; })()`);
  await slowFrames(60, 99, true);
  const p = await host.until(() => paints().find((x) => typeof x["slowMs"] === "number"), "ui.paint with slowMs");
  assert.ok((p["slowMs"] as number) >= 90, JSON.stringify(p));
  assert.deepEqual(pageErrors, []);
});

test("the paint budget's host rules go at teardown", async () => {
  await start(() => tree(...Array.from({ length: 6 }, (_, i) => ({ key: `b${i}`, tag: "div", props: { class: "b" } }))));
  await section();
  await host.push("styles", { plugin: PLUGIN, sheets: [`@scope (${SCOPE}) { :scope .b::before { content: ""; backdrop-filter: blur(2px); } }`] });
  await host.until(() => host.value<boolean>(`!!document.querySelector("style[data-bathysphere-l3-budget]")`), "the host rules");
  await host.injectShim(); // the old shim stops: its port closes, shim-l3 tears down
  await host.until(() => host.value<boolean>(`!document.querySelector("style[data-bathysphere-l3-budget]")`), "gone");
});

test("the frame backstop: no frame is watched in a hidden window, nor the gap across one; a frame over 1 s is tried, and stalls that come back with the mount shown turn the look off", async () => {
  await start();
  await section();
  await acting();
  const stall = (ms: number, frames = 1): Promise<unknown> =>
    host.value(`(() => { let n = ${frames}; const spin = () => { const t = performance.now(); while (performance.now() - t < ${ms}); if (--n > 0) requestAnimationFrame(spin); }; requestAnimationFrame(spin); return true; })()`);
  // hidden (as Steam's window minimised): a draw then is not watched
  await host.value(`(() => { window.__hidden = true; Object.defineProperty(document, "hidden", { configurable: true, get: () => window.__hidden }); document.dispatchEvent(new Event("visibilitychange")); return true; })()`);
  await host.push("surface.tree", { ...at, tree: tree({ key: "h", tag: "p", children: [{ key: "ht2", text: "hidden" }] }), rev: 2 });
  await stall(1200);
  await sleep(1500);
  assert.deepEqual(paints(), [], "nothing is watched while hidden");
  // shown again during a watch: the frame across the change is no frame
  await host.value(`(() => { window.__hidden = false; return true; })()`);
  await host.push("surface.tree", { ...at, tree: tree({ key: "v", tag: "p", children: [{ key: "vt", text: "shown" }] }), rev: 3 });
  await host.value(`(() => { requestAnimationFrame(() => { const t = performance.now(); while (performance.now() - t < 1200); document.dispatchEvent(new Event("visibilitychange")); }); return true; })()`);
  await sleep(1500);
  assert.deepEqual(paints(), [], "the gap across a visibility change is no frame");
  await host.push("surface.tree", { ...at, tree: tree({ key: "s", tag: "p", children: [{ key: "st2", text: "stall" }] }), rev: 4 });
  // a stall of Steam's (a game starting): tried, and nothing
  await stall(1200);
  await sleep(1500);
  assert.deepEqual(paints(), [], "a one-off stall is tried, and is nothing");
  // the plugin's: stalls only while its mount shows (with the one before, three strikes)
  await slowFrames(16, 1200, true);
  const p = await host.until(() => paints().find((x) => typeof x["slowMs"] === "number"), "ui.paint with slowMs", 12_000);
  assert.ok((p["slowMs"] as number) >= 1000, JSON.stringify(p));
  assert.deepEqual(pageErrors, []);
});

test("ui.layout comes at most 10 times a second; media arrivals rewrite the plugin's CSS only when it uses them, at most once a frame", async () => {
  const kids = Array.from({ length: 300 }, (_, i) => ({ key: `i${i}`, tag: "i", props: { class: "g" } }));
  const imgs = Array.from({ length: 30 }, (_, i) => ({ key: `im${i}`, tag: "img", props: { src: `asset:i${i}.png`, alt: "" } }));
  await start(() =>
    tree(
      { key: "st", tag: "style", children: [{ key: "stt", text: `@keyframes grow { from { width: 1px } to { width: 50px } } @scope (${SCOPE}) { :scope .g { display: block; height: 1px; animation: grow 0.5s infinite alternate linear; } }` }] },
      { key: "list", tag: "div", ref: true, children: kids },
    ),
  );
  await section();
  await sleep(500);
  const from = host.ops("ui.layout").length;
  await sleep(2000);
  const n = host.ops("ui.layout").length - from;
  assert.ok(n >= 5 && n <= 22, `${n} reports in 2 s`);
  // media: thirty images arrive; a pushed sheet that names none of them is not written again, one that names them
  // is written again at most once a frame
  const sheet = (refs: boolean): string => `@scope (${SCOPE}) { :scope .x { color: red; } ${refs ? Array.from({ length: 30 }, (_, i) => `:scope .a${i} { background-image: url("asset:i${i}.png"); }`).join(" ") : ""} }`;
  const writes = async (refs: boolean, rev: number): Promise<number> => {
    const before = host.ops("media.get").length;
    await host.value(`(() => { window.__writes = 0; const s = document.querySelector('style[data-bathysphere-l3-styles="${PLUGIN}"]'); new MutationObserver((l) => (window.__writes += l.length)).observe(s, { childList: true, characterData: true, subtree: true }); return true; })()`);
    await host.push("styles", { plugin: PLUGIN, sheets: [sheet(refs)] });
    const imgs = Array.from({ length: 30 }, (_, i) => ({ key: `im${i}`, tag: "img", props: { src: refs ? `asset:i${i}.png` : `asset:r${rev}-${i}.png`, alt: "" } }));
    await host.push("surface.tree", { ...at, tree: tree(...imgs), rev });
    await host.until(() => host.ops("media.get").length - before === 30, "the media");
    await sleep(300);
    return host.value<number>("window.__writes");
  };
  // the section is drawn again at most once a frame as the media arrive (one commit for many arrivals)
  await host.value(`(() => { window.__commits = []; new MutationObserver(() => window.__commits.push(performance.now())).observe(document.querySelector('${SCOPE}'), { attributes: true, attributeFilter: ["src"], subtree: true }); return true; })()`);
  assert.equal(await writes(false, 2), 1, "the push's own write only");
  const commits = await host.value<number[]>("window.__commits");
  const gaps = commits.slice(1).map((t, i) => t - commits[i]!);
  assert.ok(commits.length >= 1 && gaps.every((g) => g >= 12), `commits ${JSON.stringify(gaps)} ms apart`);
  const w = await writes(true, 3);
  assert.ok(w >= 2 && w < 15, `${w} writes for the push and 30 arrivals`);
  assert.deepEqual(pageErrors, []);
});

test("a box that is slow to measure is measured less often: ten times its cost apart, a second at most", async () => {
  await start(() =>
    tree(
      { key: "st", tag: "style", children: [{ key: "stt", text: `@keyframes grow { from { width: 1px } to { width: 50px } } @scope (${SCOPE}) { :scope .g { height: 1px; animation: grow 0.5s infinite alternate linear; } }` }] },
      { key: "g", tag: "div", ref: true, props: { class: "g" } },
    ),
  );
  await section();
  await host.value(`(() => { const e = document.querySelector('${SCOPE} .g'), f = e.getBoundingClientRect.bind(e); window.__reads = 0; window.__cost = 40; e.getBoundingClientRect = () => { window.__reads++; for (const t = performance.now(); performance.now() - t < window.__cost; ); return f(); }; return true; })()`);
  await sleep(2000);
  const reads = await host.value<number>("window.__reads");
  assert.ok(reads >= 2 && reads <= 6, `${reads} measurements in 2 s`);
  await host.value("((window.__cost = 400), (window.__reads = 0), true)");
  await host.until(async () => (await host.value<number>("window.__reads")) >= 3, "three measurements of 400 ms, a second apart");
  assert.deepEqual(pageErrors, []);
});

test("a component's box is its first host node (a class component's, one that ignores its ref), and a ref focus reaches it", async () => {
  await start(() => tree({ key: "dd", tag: "DropdownItem", ref: true, props: { rgOptions: [{ data: 0, label: "One" }], selectedOption: 0, onChange: "h:3" } }, { key: "tf", tag: "TextField", ref: true, props: { label: "Name" } }));
  await section();
  const boxes = await host.until(() => {
    const seen = Object.assign({}, ...host.ops("ui.layout").map((m) => m.p["boxes"] as object)) as Record<string, number[]>;
    return seen["dd"] && seen["tf"] ? seen : undefined;
  }, "the components' boxes");
  assert.ok(boxes["dd"]![2]! > 0 && boxes["tf"]![3]! > 0, JSON.stringify(boxes));
  await host.push("ref", { ...at, key: "dd", op: "focus" });
  await host.until(async () => (await host.fake("focused()")) === "dropdown", "the drop-down focused");
  // its first host node changes (a password field is the host line): each new one reports its box
  for (const [rev, secret] of [[2, true], [3, false], [4, true]] as const) {
    const from = host.ops("ui.layout").length;
    await host.push("surface.tree", { ...at, tree: tree({ key: "tf", tag: "TextField", ref: true, props: { label: "Name", bIsPassword: secret } }), rev });
    const b = await host.until(() => host.ops("ui.layout").slice(from).map((m) => (m.p["boxes"] as Record<string, number[]>)["tf"]).find(Boolean), `the box after rev ${rev}`);
    assert.equal(b![2]! < 500, secret, JSON.stringify(b));
  }
  assert.deepEqual(pageErrors, []);
});

test("one ui.event per DOM event, the innermost handler's; Steam's own listeners still get it", async () => {
  await start(() =>
    tree({ key: "card", tag: "div", props: { onClick: "h:1" }, children: [{ key: "b", tag: "DialogButton", props: { onClick: "h:2" }, children: [{ key: "bt", text: "Go" }] }, { key: "ct", tag: "span", props: { class: "card-text" }, children: [{ key: "ctt", text: "card" }] }] }),
  );
  await section();
  await host.value(`(window.__clicks = 0, document.addEventListener("click", () => window.__clicks++), true)`);
  await page.click(`${SCOPE} [data-label="button:Go"]`);
  await host.until(() => events("h:2")[0], "the button's click");
  await sleep(200);
  assert.equal(events("h:1").length, 0);
  // an element's handler first: the card's own click goes on too
  await page.click(`${SCOPE} .card-text`);
  await host.until(() => events("h:1")[0], "the card's click");
  assert.equal(await host.value<number>("window.__clicks"), 2);
  assert.deepEqual(pageErrors, []);
});

test("the host-written Button is a focus stop A presses; an uncontrolled TextField keeps its default; boxes are not sent again for the same tree", async () => {
  const t = (): Node =>
    tree(
      { key: "btn", tag: "Button", props: { className: "plain-btn", onClick: "h:9" }, children: [{ key: "bt", text: "Plain" }] },
      { key: "tf", tag: "TextField", props: { label: "Seed", defaultValue: "seed" } },
      { key: "plain", tag: "div", ref: true, children: [{ key: "pt", text: "plain" }] },
      buttons("First"),
    );
  await start(t);
  await section();
  await page.focus(`${SCOPE} .plain-btn`);
  await host.fake(`press("A")`);
  assert.deepEqual((await host.until(() => events("h:9")[0], "the Button's press"))["value"], { detail: { button: 1 } });
  assert.equal(await host.value<string>(`document.querySelector('${SCOPE} .fake-text-input').value`), "seed");
  await host.until(() => host.ops("ui.layout").some((m) => (m.p["boxes"] as Record<string, unknown>)["First"]) && host.ops("ui.layout").some((m) => (m.p["boxes"] as Record<string, unknown>)["plain"]), "the boxes");
  await sleep(300);
  const from = host.ops("ui.layout").length;
  await host.push("surface.tree", { ...at, tree: t(), rev: 9 });
  await sleep(400);
  assert.deepEqual(host.ops("ui.layout").slice(from).flatMap((m) => Object.keys(m.p["boxes"] as object)), []);
  assert.deepEqual(pageErrors, []);
});

test("a node with ref whose element is made again (a new tag, the same key) reports its box once, not with every later tree", async () => {
  const t = (tag: string) => (): Node => tree({ key: "plain", tag, ref: true, children: [{ key: "pt", text: "plain" }] }, buttons("First"));
  await start(t("div"));
  await section();
  await host.until(() => host.ops("ui.layout").some((m) => (m.p["boxes"] as Record<string, unknown>)["plain"]), "the box");
  // React makes the element again: its ref is called with null, then with the new element
  await host.push("surface.tree", { ...at, tree: t("section")(), rev: 9 });
  await host.until(() => host.value<boolean>(`!!document.querySelector('${SCOPE} section')`), "the new element");
  await host.push("surface.tree", { ...at, tree: t("section")(), rev: 10 });
  await sleep(400);
  const from = host.ops("ui.layout").length;
  await host.push("surface.tree", { ...at, tree: t("section")(), rev: 11 });
  await sleep(400);
  assert.deepEqual(host.ops("ui.layout").slice(from).flatMap((m) => Object.keys(m.p["boxes"] as object)), []);
  assert.deepEqual(pageErrors, []);
});

test("a view that switches targets in one render (element, §6, element) counts the new target's mount", async () => {
  await start(() => tree(buttons("First", "Second")));
  await section();
  const el = (rev: number): { ev: string; p: unknown } => ({ ev: "surface.tree", p: { ...at, tree: tree(buttons("First", "Second")), rev } });
  await host.pushAll([el(2), { ev: "surface.tree", p: { ...at, tree: { type: "panel", children: [] }, rev: 3 } }, el(4)]);
  await sleep(300);
  await host.fake(`focusLabel("button:First")`);
  await host.fake(`press("RIGHT")`);
  assert.equal(await host.fake("focused()"), "button:Second");
  await host.push("ref", { ...at, key: "First", op: "focus", noActivation: true });
  await host.until(async () => (await host.fake("focused()")) === "button:First", "the focus a user move into the mount allows");
  assert.deepEqual(pageErrors, []);
});

test("modals take tree updates, ref pushes and media; a SimpleModal is Steam's ModalRoot; Steam's parts and the host-written ones", async () => {
  await start(() =>
    tree(
      { key: "ps", tag: "PanelSection", props: { title: "Notes", spinner: true }, children: [{ key: "bi", tag: "ButtonItem", props: { layout: "below", onClick: "h:1" }, children: [{ key: "bit", text: "Save" }] }] },
      { key: "sh", tag: "DialogSubHeader", children: [{ key: "sht", text: "Sub" }] },
      { key: "sc", tag: "div", ref: true, props: { style: { height: "20px", overflow: "auto" } }, children: [{ key: "sci", tag: "div", props: { style: { height: "200px" } } }, { key: "deep", tag: "i", props: { style: { display: "block", height: "4px" } } }] },
      { key: "v", tag: "video", ref: true, props: { src: "https://video.akamai.steamstatic.com/a.webm", muted: "", loop: "" } },
      buttons("First"),
    ),
  );
  await section();
  const shown = await host.value<Record<string, unknown>>(`(() => {
    const p = document.querySelector('${SCOPE}');
    const h = p.querySelector(".DialogSubHeader");
    return { spinner: !!p.querySelector("._fakePanelSectionTitle .fake-spinner"), below: !!p.querySelector(".fake-field.fake-below"), heading: [h?.getAttribute("role"), h?.getAttribute("aria-level")] };
  })()`);
  assert.deepEqual(shown, { spinner: true, below: true, heading: ["heading", "3"] });
  // ref operations run on their nodes
  await host.until(() => host.ops("ui.layout").some((m) => (m.p["boxes"] as Record<string, unknown>)["sc"]), "the boxes");
  await host.push("ref", { ...at, key: "sc", op: "scrollTo", args: { top: 40 } });
  await host.until(() => host.value<boolean>(`document.querySelector('${SCOPE} [style*="overflow"]').scrollTop === 40`), "scrollTo");
  await host.push("ref", { ...at, key: "sc", op: "scrollBy", args: { top: 10 } });
  await host.until(() => host.value<boolean>(`document.querySelector('${SCOPE} [style*="overflow"]').scrollTop === 50`), "scrollBy");
  await host.push("ref", { ...at, key: "First", op: "focus" });
  await host.until(async () => (await host.fake("focused()")) === "button:First", "focus");
  await host.push("ref", { ...at, key: "First", op: "blur" });
  await host.until(() => host.value<boolean>(`!document.activeElement?.closest('${SCOPE}')`), "blur");
  await host.push("ref", { ...at, key: "deep", op: "scrollIntoView", args: { block: "end" } });
  await host.until(() => host.value<boolean>(`document.querySelector('${SCOPE} [style*="overflow"]').scrollTop > 150`), "scrollIntoView");
  await host.value(`(HTMLMediaElement.prototype.play = function () { this.dataset.played = "1"; return Promise.resolve(); }, HTMLMediaElement.prototype.pause = function () { this.dataset.paused = "1"; }, true)`);
  await host.push("ref", { ...at, key: "v", op: "play" });
  await host.push("ref", { ...at, key: "v", op: "pause" });
  await host.until(() => host.value<boolean>(`(() => { const v = document.querySelector('${SCOPE} video'); return v.dataset.played === "1" && v.dataset.paused === "1"; })()`), "play and pause");
  // a modal: a newer tree, a ref push on its node, its media
  const m = (text: string): Node => ({ type: "elements", children: [{ key: "mr", tag: "SimpleModal", children: [{ key: "mt", text }, { key: "mi", tag: "img", props: { src: "asset:modal.png", alt: "" } }, buttons("Inside")] }] });
  await host.push("modal.open", { ...at, pluginName: "Notes", modalId: "m:1", tree: m("first"), rev: 3 });
  await host.until(() => host.value<boolean>(`!!document.querySelector(".ModalRoot")?.textContent.includes("first")`), "a SimpleModal in Steam's ModalRoot");
  assert.equal(await host.value<boolean>(`[...document.querySelectorAll(".ModalRoot .bathysphere-l3-modal-bar, .ModalRoot [data-bs-plugin]")][0].classList.contains("bathysphere-l3-modal-bar")`), true, "its bar first");
  await host.until(() => host.value<boolean>(`(document.querySelector(".ModalRoot img")?.src ?? "").startsWith("blob:")`), "its media");
  await host.push("surface.tree", { plugin: PLUGIN, surface: "modal", id: "m:1", tree: m("second"), rev: 4 });
  await host.until(() => host.value<boolean>(`!!document.querySelector(".ModalRoot")?.textContent.includes("second")`), "the newer tree");
  await host.push("ref", { plugin: PLUGIN, surface: "modal", id: "m:1", key: "Inside", op: "focus" });
  await host.until(async () => (await host.fake("focused()")) === "button:Inside", "a ref focus in the modal");
  await host.fake(`press("B")`);
  await host.until(() => host.ops("surface.close").some((x) => x.p["id"] === "m:1"), "B closes it");
  assert.deepEqual(pageErrors, []);
});


const openUrl = (over?: string): Record<string, unknown> => ({ dialogId: "d:1", plugin: PLUGIN, pluginName: "Notes", kind: "confirm", ...(over ? { over } : {}), title: "Open this page?", body: "https://evil.example/", ok: "Open", cancel: "Close" });
const claim = (): Node => ({
  type: "elements",
  children: [{ key: "cm", tag: "ConfirmModal", props: { strDescription: "Press RIGHT, then A", strOKButtonText: "Claim", onOK: "h:20" }, children: [{ key: "ts", slot: "strTitle", children: [{ key: "tt", text: "Claim your reward" }] }, { key: "p", tag: "p", children: [{ key: "pt", text: "modal body" }] }] }],
});
/** Where the host dialog is: in a sheet, the last of Steam's modals, hit at its centre, drawn whole; and how many of the plugin's mounts in the modals are shown. */
const onTop = (): Promise<Record<string, unknown>> =>
  host.value<Record<string, unknown>>(`(() => {
    const layer = document.querySelector(".bs-layer");
    const r = layer?.getBoundingClientRect();
    const hit = r && document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
    const shown = [...document.querySelectorAll(".fake-modal-dialog [data-bathysphere-l3-mount]")].filter((m) => m.getBoundingClientRect().height > 0).length;
    return { sheet: !!layer?.closest(".bathysphere-l3-sheet"), last: [...document.querySelectorAll(".fake-modal-layer")].at(-1)?.contains(layer) ?? false, hit: !!hit?.closest(".bs-layer"), whole: (layer?.querySelector(".bs-sheet")?.getBoundingClientRect().height ?? 0) > 120, shown };
  })()`);

test("a host dialog over an element-tree modal is a sheet on top of it, drawn whole, with Steam's focus; the plugin's modal stays as it is under it and gets no presses", async () => {
  await start();
  await section();
  // Steam's dialog has a transform (a fixed layer in it is held to its box)
  await host.value(`(document.head.appendChild(Object.assign(document.createElement("style"), { textContent: ".fake-modal-dialog { transform: translateZ(0) }" })), true)`);
  await host.push("modal.open", { ...at, pluginName: "Notes", modalId: "m:1", tree: claim(), rev: 3 });
  await host.until(() => host.value<boolean>(`!!document.querySelector('.fake-modal-dialog ${SCOPE}')`), "the modal");
  await host.push("dialog.open", openUrl("m:1"));
  await host.until(async () => (await host.fake("focused()")) === "bathysphere-l3-sheet", "Steam's focus in the dialog");
  assert.deepEqual(await onTop(), { sheet: true, last: true, hit: true, whole: true, shown: 2 });
  await page.screenshot({ path: join(SHOTS, "elements-dialog-over-modal.png") });
  // the D-pad stays in it
  for (const b of ["DOWN", "LEFT", "UP", "DOWN", "LEFT"]) await host.fake(`press(${JSON.stringify(b)})`);
  assert.equal(await host.fake("focused()"), "bathysphere-l3-sheet");
  // a press that reaches the plugin's own OK under it sends nothing
  assert.equal(await host.fake(`focusLabel("primary:[object Object]")`), true);
  await host.fake(`press("A")`);
  await sleep(200);
  assert.deepEqual(host.ops("ui.event"), []);
  // A answers the dialog, and only the dialog; the modal is as it was
  await page.focus(".bathysphere-l3-sheet");
  await host.fake(`press("A")`);
  assert.equal((await host.until(() => host.ops("dialog.answer")[0], "dialog.answer")).p["dialogId"], "d:1");
  assert.deepEqual(host.ops("ui.event"), []);
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector(".bathysphere-l3-sheet")`)), "the sheet closed");
  assert.equal((await onTop())["shown"], 2);
  assert.deepEqual(pageErrors, []);
});

test("a tall host dialog in a sheet scrolls in itself: the sheet stays within the screen and Steam's dialog does not scroll", async () => {
  await start();
  await section();
  await host.push("modal.open", { ...at, pluginName: "Notes", modalId: "m:1", tree: claim(), rev: 3 });
  await host.until(() => host.value<boolean>(`!!document.querySelector('.fake-modal-dialog ${SCOPE}')`), "the modal");
  // the most §5.3 lets a details dialog hold: a 4 KiB body and 32 lines
  const lines = Array.from({ length: 32 }, (_, i) => `Line ${i + 1}: ${"detail ".repeat(30)}`.slice(0, 200));
  await host.push("dialog.open", { dialogId: "d:1", plugin: PLUGIN, pluginName: "Notes", kind: "details", over: "m:1", title: "About", body: "word ".repeat(819), lines });
  await host.until(() => host.value<boolean>(`!!document.querySelector(".bathysphere-l3-sheet .bs-sheet")`), "the sheet");
  const box = await host.value<Record<string, unknown>>(`(() => {
    const s = document.querySelector(".bathysphere-l3-sheet .bs-sheet");
    const d = s.closest(".fake-modal-dialog");
    const r = s.getBoundingClientRect();
    return { scrolls: s.scrollHeight > s.clientHeight + 1, dialogScrolls: d.scrollHeight > d.clientHeight + 1, inView: r.top >= 0 && r.bottom <= innerHeight };
  })()`);
  assert.deepEqual(box, { scrolls: true, dialogScrolls: false, inView: true });
  assert.deepEqual(pageErrors, []);
});

test("an element-tree modal that opens over a host dialog: the dialog moves into a sheet on top of it", async () => {
  await start();
  await section();
  await host.push("dialog.open", openUrl());
  await host.until(() => host.value<boolean>(`!!document.querySelector(".bs-layer")`), "the dialog");
  await host.push("modal.open", { ...at, pluginName: "Notes", modalId: "m:9", tree: claim(), rev: 3 });
  await host.until(async () => (await onTop())["sheet"] === true, "the dialog in a sheet");
  assert.deepEqual(await onTop(), { sheet: true, last: true, hit: true, whole: true, shown: 2 });
  assert.equal(await host.value<number>(`document.querySelectorAll(".bs-layer").length`), 1);
  await host.until(async () => (await host.fake("focused()")) === "bathysphere-l3-sheet", "Steam's focus in it");
  await host.fake(`press("A")`);
  await host.until(() => host.ops("dialog.answer")[0], "dialog.answer");
  assert.deepEqual(host.ops("ui.event"), []);
  assert.deepEqual(pageErrors, []);
});

test("the modal's bar stays in view: Steam's dialog never scrolls (the plugin's parts scroll in their own boxes)", async () => {
  await start();
  await section();
  const t = {
    type: "elements",
    children: [
      {
        key: "cm",
        tag: "ConfirmModal",
        props: { strTitle: "Notes", strOKButtonText: "Sign in ".repeat(200), className: "DialogButton gpfocus", modalClassName: "x" },
        children: [
          { key: "d", slot: "strDescription", children: [{ key: "tall", tag: "div", props: { style: { height: "900px" } } }, { key: "fb", tag: "div", children: [{ key: "fbt", text: "Steam Guard: sign in again" }] }] },
          { key: "body", tag: "div", props: { style: { height: "1400px" } } },
          { key: "pw", tag: "div", ref: true, children: [{ key: "pwt", text: "Password: ________" }] },
        ],
      },
    ],
  };
  await host.push("modal.open", { ...at, pluginName: "Notes", modalId: "m:3", tree: t, rev: 3 });
  await host.until(() => host.value<boolean>(`!!document.querySelector('.fake-modal-dialog .bathysphere-l3-modal-bar')`), "the modal");
  await host.until(() => host.ops("ui.layout").some((m) => m.p["id"] === "m:3" && (m.p["boxes"] as Record<string, unknown>)["pw"]), "the box");
  const bar = (): Promise<Record<string, unknown>> =>
    host.value<Record<string, unknown>>(`(() => {
      const d = document.querySelector(".fake-modal-dialog"), b = d.querySelector(".bathysphere-l3-modal-bar").getBoundingClientRect(), r = d.getBoundingClientRect();
      return { scrolls: d.scrollHeight > d.clientHeight + 1, seen: b.top >= r.top && b.bottom <= r.bottom && b.top >= 0 };
    })()`);
  assert.deepEqual(await bar(), { scrolls: false, seen: true });
  await host.push("ref", { plugin: PLUGIN, surface: "modal", id: "m:3", key: "pw", op: "scrollIntoView", args: { block: "end" } });
  await sleep(300);
  assert.deepEqual(await bar(), { scrolls: false, seen: true });
  await page.focus(".fake-modal-dialog .DialogButton.Primary");
  await sleep(200);
  assert.deepEqual(await bar(), { scrolls: false, seen: true });
  // a plugin's className and modalClassName never reach Steam's containers
  assert.equal(await host.value<string>(`document.querySelector(".fake-modal-dialog .DialogHeader").dataset.props`), "children closeModal onCancel strDescription strOKButtonText strTitle");
  assert.deepEqual(pageErrors, []);
});

test("a ModalRoot keeps its own props, never its class names; Steam's marquee reports the box of its node, not of a portal", async () => {
  await start(() => tree({ key: "mq", tag: "Marquee", ref: true, children: [{ key: "mqt", text: "scrolling" }] }));
  await section();
  assert.equal(await host.value<boolean>(`!!document.querySelector('${SCOPE} .fake-marquee') && !!document.querySelector("body > .fake-marquee-echo")`), true, "Steam's marquee, with its portal");
  await host.until(() => host.ops("ui.layout").some((m) => (m.p["boxes"] as Record<string, number[]>)["mq"]?.[2]), "the marquee's box");
  const tall = { key: "tall", tag: "div", props: { style: { height: "1400px" } } };
  const root = { type: "elements", children: [{ key: "mr", tag: "ModalRoot", props: { bAllowFullSize: true, onOK: "h:31", className: "DialogButton", modalClassName: "x", bCancelDisabled: true, bDisableBackgroundDismiss: true, onEscKeypress: "h:32" }, children: [{ key: "mrt", text: "root" }, tall] }] };
  await host.push("modal.open", { ...at, pluginName: "Notes", modalId: "m:2", tree: root, rev: 4 });
  await host.until(() => host.value<boolean>(`!!document.querySelector(".ModalRoot")`), "the modal");
  assert.equal(await host.value<string>(`document.querySelector(".ModalRoot").dataset.props`), "bAllowFullSize children closeModal onCancel onOK");
  // its content, alone in Steam's dialog, takes the 64% of the window a ConfirmModal's three parts share; the bar stays in view
  const shown = await host.value<Record<string, unknown>>(`(() => {
    const d = document.querySelector(".fake-modal-dialog"), b = d.querySelector(".bathysphere-l3-modal-bar").getBoundingClientRect();
    return { scrolls: d.scrollHeight > d.clientHeight + 1, seen: b.top >= 0, content: Math.round(d.querySelector("[data-bathysphere-l3-mount]").getBoundingClientRect().height) };
  })()`);
  assert.deepEqual(shown, { scrolls: false, seen: true, content: 512 });
  assert.deepEqual(pageErrors, []);
});

test("a component keeps its node as its ref mark comes and goes; nested enter handlers all send; a disabled Button sends nothing", async () => {
  const t = (mark: boolean): Node =>
    tree(
      { key: "tf", tag: "TextField", ...(mark ? { ref: true } : {}), props: { label: "Name", value: "Ada", onChange: "h:8" } },
      { key: "out", tag: "div", props: { class: "out", onMouseEnter: "h:40" }, children: [{ key: "in", tag: "span", props: { class: "in", onMouseEnter: "h:41" }, children: [{ key: "it", text: "hover" }] }] },
      { key: "off", tag: "Button", props: { className: "off-btn", disabled: true, onClick: "h:42" }, children: [{ key: "ot", text: "Off" }] },
    );
  await start(() => t(false));
  await section();
  await page.focus(`${SCOPE} .fake-text-input`);
  await page.keyboard.type("Bo");
  await host.value(`(document.querySelector('${SCOPE} .fake-text-input').__probe = 1, true)`);
  await host.push("surface.tree", { ...at, tree: t(true), rev: 2 });
  await host.until(() => host.ops("ui.layout").some((m) => (m.p["boxes"] as Record<string, unknown>)["tf"]), "the box");
  const kept = await host.value<Record<string, unknown>>(`(() => { const i = document.querySelector('${SCOPE} .fake-text-input'); return { same: i.__probe === 1, value: i.value, focused: document.activeElement === i }; })()`);
  assert.deepEqual(kept, { same: true, value: "AdaBo", focused: true });
  await page.mouse.move(1, 1);
  const r = await host.value<number[]>(`(() => { const b = document.querySelector('${SCOPE} .in').getBoundingClientRect(); return [b.left + b.width / 2, b.top + b.height / 2]; })()`);
  await page.mouse.move(r[0]!, r[1]!);
  await host.until(() => events("h:40")[0] && events("h:41")[0], "both enters");
  assert.equal(await host.value<string | null>(`document.querySelector('${SCOPE} .off-btn').getAttribute("tabindex")`), null);
  await page.click(`${SCOPE} .off-btn`);
  await sleep(200);
  assert.equal(events("h:42").length, 0);
  assert.deepEqual(pageErrors, []);
});


test("a component marked, unmarked and marked again reports its box again; a textarea's doc is not drawn", async () => {
  const doc = { v: 1, blocks: [{ t: "p", inl: [{ t: "text", s: "x".repeat(500) }] }, { t: "p", inl: [{ t: "text", s: "y".repeat(500) }] }] };
  const t = (mark: boolean): Node => tree({ key: "db", tag: "DialogButton", ...(mark ? { ref: true } : {}), props: { onClick: "h:4" }, children: [{ key: "dbt", text: "Go" }] }, { key: "ta", tag: "textarea", doc });
  const boxes = (): number => host.ops("ui.layout").filter((m) => (m.p["boxes"] as Record<string, unknown>)["db"]).length;
  await start(() => t(true));
  await section();
  await host.until(() => boxes() > 0, "the box");
  await host.push("surface.tree", { ...at, tree: t(false), rev: 2 });
  await sleep(300);
  const before = boxes();
  await host.push("surface.tree", { ...at, tree: t(true), rev: 3 });
  await host.until(() => boxes() > before, "the box again");
  // a doc fed past hostd on a textarea (which holds no blocks) is not drawn: no error, the section stays
  assert.equal(await host.value<string>(`document.querySelector('${SCOPE} textarea').value`), "");
  assert.deepEqual(pageErrors, []);
});

test("a commit ends a user move of Steam's focus for the plugin's trees in that document, not another plugin's", async () => {
  const OTHER = "io.example.other";
  const ids: Record<string, [number, string[]]> = { notes: [7, ["A1", "A2", "A3"]], notes2: [9, ["B1", "B2", "B3"]], other: [11, ["C1", "C2"]] };
  await start();
  host.answers.set("surface.open", (m) => ({ inst: ids[String(m.p["id"])]![0], tree: tree(buttons(...ids[String(m.p["id"])]![1])), rev: 1 }));
  await host.push("l3.mounts", {
    points: [...MOUNTS.points, { plugin: PLUGIN, pluginName: "Notes", point: "gamePage", id: "notes2", title: "Notes 2" }, { plugin: OTHER, pluginName: "Other", point: "gamePage", id: "other", title: "Other" }],
  });
  await host.fake(`navigate("/routes/library/app/570")`);
  await host.until(() => host.value<boolean>(`["A3", "B3", "C2"].every((k) => !!document.querySelector('[data-label="button:' + k + '"]'))`), "three sections");
  // the pointer into the first section, a key, then that section's commit drops the focused node and Steam's focus
  // lands in the plugin's other section: no user move there
  await page.click(`[data-label="button:A1"]`);
  await page.keyboard.press("Shift");
  await host.push("surface.tree", { ...at, tree: tree(buttons("A2", "A3")), rev: 5 });
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector('[data-label="button:A1"]')`)), "the commit");
  await host.value(`(document.querySelector('[data-label="button:B2"]').focus(), true)`);
  await host.push("ref", { ...at, id: "notes2", inst: 9, key: "B3", op: "focus", noActivation: true });
  await sleep(200);
  assert.equal(await host.fake("focused()"), "button:B2");
  // a key, another plugin's commit, then the key moves Steam's focus in the section: the user's move there
  await page.keyboard.press("Shift");
  await host.push("surface.tree", { plugin: OTHER, surface: "gamePageSection", id: "other", inst: 11, tree: tree(buttons("C2")), rev: 2 });
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector('[data-label="button:C1"]')`)), "the other plugin's commit");
  await host.fake(`focusLabel("button:A2")`);
  await host.push("ref", { ...at, key: "A3", op: "focus", noActivation: true });
  await host.until(async () => (await host.fake("focused()")) === "button:A3", "the plugin's focus after the user's move");
  assert.deepEqual(pageErrors, []);
});

test("a Quick Access tab's host dialog drawn in a modal of the main window has the renderer's styles there", async () => {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  await ctx.addInitScript("window.__qamInFrame = true");
  const errors: string[] = [];
  const o = await openFakeSteam(ctx, "/routes/library/home", errors);
  const h = o.host;
  h.answers.set("surface.open", () => ({ inst: 8, tree: tree(buttons("First")), rev: 1 }));
  await h.injectShim();
  await h.until(() => h.ops("hello").length > 0, "hello");
  assert.match(await h.injectL3({ clstamp: CLSTAMP, bundler: "webpack", pack: testPack("webpack") }), /started/);
  await h.push("l3.mounts", MOUNTS);
  await h.until(() => h.lastHealth("elements"), "elements health");
  const frame = `document.getElementById("qam-frame").contentDocument`;
  await h.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await h.until(() => h.value<boolean>(`!!${frame}.querySelector(".bathysphere-l3-qam-list")`), "the list");
  await h.fake(`focusLabel(${JSON.stringify(QAM_ENTRY)})`);
  await h.fake(`press("A")`);
  await h.until(() => h.value<boolean>(`!!${frame}.querySelector('${SCOPE}')`), "the panel's element tree");
  const q = { plugin: PLUGIN, surface: "quickAccessTab", id: "qam", inst: 8 };
  await h.push("modal.open", { ...q, pluginName: "Notes", modalId: "m:1", tree: claim(), rev: 3 });
  await h.until(() => h.value<boolean>(`!!document.querySelector('.fake-modal-dialog ${SCOPE}')`), "the modal in the main window");
  await h.push("dialog.open", openUrl("m:1"));
  await h.until(() => h.value<boolean>(`!!document.querySelector(".fake-modal-dialog .bs-layer")`), "the dialog's sheet");
  assert.deepEqual(await h.value<string[]>(`(() => { const l = getComputedStyle(document.querySelector(".fake-modal-dialog .bs-layer")); return [l.position, l.display]; })()`), ["static", "flex"]); // the renderer's flex, in the sheet's flow
  // a renderer made in the main window afterwards (a game page section's) installs no second copy of its sheet
  const sheets = await h.value<number>("document.adoptedStyleSheets.length");
  await h.fake(`navigate("/routes/library/app/570")`);
  await h.until(() => h.value<boolean>(`[...document.querySelectorAll('${SCOPE}')].some((e) => !e.closest(".fake-modal-dialog") && e.textContent.includes("Save the note"))`), "the section");
  assert.equal(await h.value<number>("document.adoptedStyleSheets.length"), sheets);
  assert.deepEqual(errors, []);
  await ctx.close();
});

test("a Quick Access tab's modal and menu stay open when Steam hides Quick Access for them; Quick Access shown again soon after resumes the instance, else it closes", async () => {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  await ctx.addInitScript("window.__qamInFrame = true");
  const errors: string[] = [];
  const o = await openFakeSteam(ctx, "/routes/library/home", errors);
  const h = o.host;
  h.answers.set("surface.open", () => ({ inst: 8, tree: tree(buttons("First")), rev: 1 }));
  await h.injectShim();
  await h.until(() => h.ops("hello").length > 0, "hello");
  assert.match(await h.injectL3({ clstamp: CLSTAMP, bundler: "webpack", pack: testPack("webpack") }), /started/);
  await h.push("l3.mounts", MOUNTS);
  await h.until(() => h.lastHealth("elements"), "elements health");
  const frame = `document.getElementById("qam-frame").contentDocument`;
  const q = { plugin: PLUGIN, surface: "quickAccessTab", id: "qam", inst: 8 };
  const tabCloses = (): number => h.ops("surface.close").filter((m) => m.p["surface"] === "quickAccessTab").length;
  const shown = (sel: string): Promise<boolean> => h.value<boolean>(`!!document.querySelector('${sel} ${SCOPE}')`);
  await h.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await h.until(() => h.value<boolean>(`!!${frame}.querySelector(".bathysphere-l3-qam-list")`), "the list");
  await h.fake(`focusLabel(${JSON.stringify(QAM_ENTRY)})`);
  await h.fake(`press("A")`);
  await h.until(() => h.value<boolean>(`!!${frame}.querySelector('${SCOPE}')`), "the panel's element tree");
  // a ConfirmModal: Steam hides Quick Access as it opens; the modal and the tab's instance stay
  await h.push("modal.open", { ...q, pluginName: "Notes", modalId: "m:1", tree: claim(), rev: 3 });
  await h.until(() => shown(".fake-modal-dialog"), "the modal");
  assert.equal(await h.fake("qamShown()"), false);
  await sleep(300);
  assert.equal(await shown(".fake-modal-dialog"), true, "the modal stays");
  assert.equal(tabCloses(), 0);
  // the hidden panel takes no focus, and its OK reaches hostd
  await h.push("ref", { ...q, key: "First", op: "focus" });
  assert.equal(await h.value<boolean>(`(document.querySelector(".fake-modal-dialog [data-label^='primary:']").focus(), true)`), true);
  await h.fake(`press("A")`);
  assert.deepEqual(await h.until(() => h.ops("ui.event").find((m) => m.p["handler"] === "h:20")?.p, "onOK"), { plugin: PLUGIN, surface: "modal", id: "m:1", handler: "h:20", rev: 3 });
  assert.equal(await h.value<boolean>(`!!${frame}.activeElement?.closest('${SCOPE}')`), false);
  // B closes it and Steam shows Quick Access again: the same instance, its panel shown
  await h.fake(`set({ qamBack: true })`);
  await h.fake(`press("B")`);
  await h.until(() => h.fake("qamShown()"), "Quick Access again");
  await sleep(1200);
  assert.equal(tabCloses(), 0);
  assert.equal(h.ops("surface.open").length, 1);
  assert.equal(await h.value<boolean>(`${frame}.querySelector('${SCOPE}')?.checkVisibility() ?? false`), true);
  // a modal after which Quick Access stays hidden: the instance closes a second after it (and 3 s after Quick Access hid)
  await h.fake(`set({ qamBack: false })`);
  await h.push("modal.open", { ...q, pluginName: "Notes", modalId: "m:4", tree: claim(), rev: 3 });
  await h.until(() => shown(".fake-modal-dialog"), "the second modal");
  assert.equal(await h.fake("qamShown()"), false);
  await h.value(`document.querySelector(".fake-modal-dialog [data-label^='primary:']").focus()`);
  await h.fake(`press("B")`);
  await h.until(async () => !(await shown(".fake-modal-dialog")), "the second modal closed");
  await sleep(500);
  assert.equal(tabCloses(), 0);
  await h.until(() => tabCloses() === 1, "the tab's instance closed");
  // a menu: the same; Quick Access shown with another tab closes the instance and the menu
  await h.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await h.until(() => h.ops("surface.open").length === 2, "the panel again");
  await h.until(() => h.value<boolean>(`!!${frame}.querySelector('${SCOPE}')`), "its element tree");
  const menu = { type: "elements", children: [{ key: "mn", tag: "Menu", props: { label: "Sort by" }, children: [{ key: "mi", tag: "MenuItem", props: { onSelected: "h:41" }, children: [{ key: "mit", text: "Name" }] }] }] };
  await h.push("modal.open", { ...q, pluginName: "Notes", modalId: "m:2", tree: menu, rev: 4 });
  await h.until(() => shown(".fake-context-menu-layer"), "the menu");
  assert.equal(await h.fake("qamShown()"), false);
  await sleep(300);
  assert.equal(await shown(".fake-context-menu-layer"), true, "the menu stays");
  assert.equal(await h.fake(`focusLabel("menu:Name")`), true);
  await h.fake(`press("A")`);
  assert.deepEqual(await h.until(() => h.ops("ui.event").find((m) => m.p["handler"] === "h:41")?.p, "onSelected"), { plugin: PLUGIN, surface: "modal", id: "m:2", handler: "h:41", rev: 4 });
  await h.push("modal.open", { ...q, pluginName: "Notes", modalId: "m:3", tree: menu, rev: 5 });
  await h.until(() => shown(".fake-context-menu-layer"), "the menu again");
  assert.equal(tabCloses(), 1);
  await h.fake(`qam(true, "notifications")`);
  await h.until(() => tabCloses() === 2, "the tab's instance closed");
  await h.until(async () => !(await shown(".fake-context-menu-layer")), "the menu closed");
  assert.deepEqual(errors, []);
  await ctx.close();
});

test("a Quick Access tab's host dialog opens in Steam's main window, also after the plugin closed Quick Access; the hidden instance waits 3 s for one", async () => {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  await ctx.addInitScript("window.__qamInFrame = true");
  const errors: string[] = [];
  const o = await openFakeSteam(ctx, "/routes/library/home", errors);
  const h = o.host;
  h.answers.set("surface.open", () => ({ inst: 8, tree: tree(buttons("First")), rev: 1 }));
  await h.injectShim();
  await h.until(() => h.ops("hello").length > 0, "hello");
  assert.match(await h.injectL3({ clstamp: CLSTAMP, bundler: "webpack", pack: testPack("webpack") }), /started/);
  await h.push("l3.mounts", MOUNTS);
  await h.until(() => h.lastHealth("elements"), "elements health");
  const frame = `document.getElementById("qam-frame").contentDocument`;
  const tabCloses = (): number => h.ops("surface.close").filter((m) => m.p["surface"] === "quickAccessTab").length;
  const sheet = (): Promise<boolean> => h.value<boolean>(`!!document.querySelector(".fake-modal-layer .bs-layer") && !${frame}.querySelector(".bs-layer")`);
  const answer = async (id: string): Promise<unknown> => (await h.until(() => h.ops("dialog.answer").find((m) => m.p["dialogId"] === id)?.p, `the answer to ${id}`))["value"];
  const panel = (): Promise<boolean> => h.value<boolean>(`!!${frame}.querySelector('${SCOPE}')`);
  await h.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await h.until(() => h.value<boolean>(`!!${frame}.querySelector(".bathysphere-l3-qam-list")`), "the list");
  await h.fake(`focusLabel(${JSON.stringify(QAM_ENTRY)})`);
  await h.fake(`press("A")`);
  await h.until(panel, "the panel's element tree");
  // Steam's dialog has a transform (a fixed layer in it is held to its box)
  await h.value(`(document.head.appendChild(Object.assign(document.createElement("style"), { textContent: ".fake-modal-dialog { transform: translateZ(0) }" })), true)`);
  // Decky's link: CloseSideMenus, then NavigateToExternalWeb; the sheet comes once Quick Access has closed
  await h.push("sideMenus.close", {});
  await h.until(async () => !(await h.fake<boolean>("qamShown()")), "Quick Access closed");
  await sleep(300);
  await h.push("dialog.open", openUrl());
  await h.until(sheet, "the sheet in Steam's main window");
  // drawn whole: its title, address and buttons, not squeezed into the modal's box
  assert.ok((await h.value<number>(`document.querySelector(".fake-modal-layer .bs-sheet").getBoundingClientRect().height`)) > 120);
  await h.until(async () => (await h.fake("focused()")) === "bathysphere-l3-sheet", "Steam's focus in it");
  await h.fake(`press("A")`);
  // (focus starts on the confirm's OK, §5.3)
  assert.equal(await answer("d:1"), true);
  await h.until(async () => !(await h.value<boolean>(`!!document.querySelector(".fake-modal-layer")`)), "the sheet closed");
  assert.equal(tabCloses(), 0);
  // Quick Access stays closed: the instance closes 3 s later
  await h.until(() => tabCloses() === 1, "the instance closed");
  // with Quick Access shown: Steam hides it for the sheet and shows it again after, and the panel resumes
  await h.fake(`set({ qamBack: true })`);
  await h.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await h.until(() => h.ops("surface.open").length === 2, "the panel again");
  await h.until(panel, "its element tree");
  await h.push("dialog.open", { ...openUrl(), dialogId: "d:2" });
  await h.until(sheet, "the second sheet");
  assert.equal(await h.fake("qamShown()"), false);
  await h.until(async () => (await h.fake("focused()")) === "bathysphere-l3-sheet", "Steam's focus in it");
  await h.fake(`press("B")`);
  assert.equal(await answer("d:2"), false);
  await h.until(() => h.fake("qamShown()"), "Quick Access again");
  await sleep(1200);
  assert.equal(tabCloses(), 1);
  assert.equal(h.ops("surface.open").length, 2);
  // hidden with nothing open, the instance stays 3 s
  await h.fake(`qam(false)`);
  await sleep(1500);
  assert.equal(tabCloses(), 1);
  await h.until(() => tabCloses() === 2, "the instance closed");
  assert.deepEqual(errors, []);
  await ctx.close();
});

test("a Quick Access tab's sheet stays on top of an element-tree modal that opens, and is still there when that modal closes", async () => {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  await ctx.addInitScript("window.__qamInFrame = true");
  const errors: string[] = [];
  const o = await openFakeSteam(ctx, "/routes/library/home", errors);
  const h = o.host;
  h.answers.set("surface.open", () => ({ inst: 8, tree: tree(buttons("First")), rev: 1 }));
  await h.injectShim();
  await h.until(() => h.ops("hello").length > 0, "hello");
  assert.match(await h.injectL3({ clstamp: CLSTAMP, bundler: "webpack", pack: testPack("webpack") }), /started/);
  await h.push("l3.mounts", MOUNTS);
  await h.until(() => h.lastHealth("elements"), "elements health");
  const frame = `document.getElementById("qam-frame").contentDocument`;
  await h.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await h.until(() => h.value<boolean>(`!!${frame}.querySelector(".bathysphere-l3-qam-list")`), "the list");
  await h.fake(`focusLabel(${JSON.stringify(QAM_ENTRY)})`);
  await h.fake(`press("A")`);
  await h.until(() => h.value<boolean>(`!!${frame}.querySelector('${SCOPE}')`), "the panel");
  /** Where the dialog is: how many Steam modals, whether the one it is in holds the plugin's modal, whether it is hit at its centre. */
  const where = (): Promise<Record<string, unknown>> =>
    h.value<Record<string, unknown>>(`(() => {
      const layer = document.querySelector(".bs-layer");
      const r = layer?.getBoundingClientRect();
      const hit = r && document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      return { modals: document.querySelectorAll(".fake-modal-layer").length, withPlugin: !!layer?.closest(".fake-modal-layer")?.querySelector("${SCOPE.replace(/"/g, '\\"')}"), hit: !!hit?.closest(".bs-layer"), inQam: !!${frame}.querySelector(".bs-layer") };
    })()`);
  await h.push("dialog.open", openUrl());
  await h.until(async () => (await where())["hit"] === true, "the sheet");
  assert.deepEqual(await where(), { modals: 1, withPlugin: false, hit: true, inQam: false });
  const q = { plugin: PLUGIN, surface: "quickAccessTab", id: "qam", inst: 8 };
  await h.push("modal.open", { ...q, pluginName: "Notes", modalId: "m:1", tree: claim(), rev: 3 });
  await h.until(async () => (await where())["modals"] === 2, "the modal under the sheet");
  assert.deepEqual(await where(), { modals: 2, withPlugin: false, hit: true, inQam: false });
  assert.equal(await h.value<boolean>(`[...document.querySelectorAll(".fake-modal-layer")].at(-1).contains(document.querySelector(".bs-layer"))`), true);
  await h.push("modal.closed", { plugin: PLUGIN, modalId: "m:1" });
  await h.until(async () => (await where())["modals"] === 1, "the modal closed");
  assert.deepEqual(await where(), { modals: 1, withPlugin: false, hit: true, inQam: false });
  assert.deepEqual(h.ops("dialog.answer"), []);
  await h.until(async () => (await h.fake("focused()")) === "bathysphere-l3-sheet", "Steam's focus in it");
  await h.fake(`press("B")`);
  assert.deepEqual(await h.until(() => h.ops("dialog.answer")[0]?.p, "the answer"), { dialogId: "d:1", value: false });
  await h.until(async () => (await where())["modals"] === 0, "closed");
  // Quick Access still hidden: the instance waits 3 s after the last of them closed, for a dialog a press in it leads to
  await sleep(2000);
  assert.equal(h.ops("surface.close").length, 0);
  await h.until(() => h.ops("surface.close").length === 1, "the instance closed");
  assert.deepEqual(errors, []);
  await ctx.close();
});

test("Quick Access shown again after a sheet over the tab's modal: the panel gets back the element Steam's focus had, where Steam left it outside the panel", async () => {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  await ctx.addInitScript("window.__qamInFrame = true");
  const errors: string[] = [];
  const o = await openFakeSteam(ctx, "/routes/library/home", errors);
  const h = o.host;
  h.answers.set("surface.open", () => ({ inst: 8, tree: tree(buttons("First", "Second")), rev: 1 }));
  await h.injectShim();
  await h.until(() => h.ops("hello").length > 0, "hello");
  assert.match(await h.injectL3({ clstamp: CLSTAMP, bundler: "webpack", pack: testPack("webpack") }), /started/);
  await h.push("l3.mounts", MOUNTS);
  await h.until(() => h.lastHealth("elements"), "elements health");
  const frame = `document.getElementById("qam-frame").contentDocument`;
  const focusedInQam = (): Promise<string> => h.value<string>(`(${frame}.activeElement?.textContent ?? "").trim()`);
  await h.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await h.until(() => h.value<boolean>(`!!${frame}.querySelector(".bathysphere-l3-qam-list")`), "the list");
  await h.fake(`focusLabel(${JSON.stringify(QAM_ENTRY)})`);
  await h.fake(`press("A")`);
  await h.until(() => h.value<boolean>(`!!${frame}.querySelector('${SCOPE}')`), "the panel");
  assert.equal(await h.fake(`focusLabel("button:Second")`), true);
  await h.until(async () => (await focusedInQam()) === "Second", "Steam's focus on Second");
  // the tab's modal (Steam hides Quick Access and shows it again after the last modal), then a sheet on top
  await h.fake(`set({ qamBack: true })`);
  const q = { plugin: PLUGIN, surface: "quickAccessTab", id: "qam", inst: 8 };
  await h.push("modal.open", { ...q, pluginName: "Notes", modalId: "m:1", tree: claim(), rev: 3 });
  await h.until(() => h.value<boolean>(`!!document.querySelector('.fake-modal-dialog ${SCOPE}')`), "the modal");
  await h.push("dialog.open", openUrl("m:1"));
  await h.until(() => h.value<boolean>(`!!document.querySelector(".bathysphere-l3-sheet")`), "the sheet");
  await h.push("dialog.closed", { dialogId: "d:1" });
  // Steam gives the stack's focus back to the menu's tabs: outside the panel
  await h.value(`(${frame}.activeElement?.blur(), true)`);
  await h.push("modal.closed", { plugin: PLUGIN, modalId: "m:1" });
  await h.until(() => h.fake("qamShown()"), "Quick Access again");
  await h.until(async () => (await focusedInQam()) === "Second", "Second has the focus again");
  assert.equal(h.ops("surface.open").length, 1);
  // the element is gone by then (the plugin's tree changed while Quick Access was hidden): the panel's first stop
  await h.push("modal.open", { ...q, pluginName: "Notes", modalId: "m:2", tree: claim(), rev: 4 });
  await h.until(() => h.value<boolean>(`!!document.querySelector('.fake-modal-dialog ${SCOPE}')`), "the second modal");
  await h.push("surface.tree", { ...q, tree: tree(buttons("Third", "Fourth")), rev: 5 });
  await h.push("dialog.open", { ...openUrl("m:2"), dialogId: "d:2" });
  await h.until(() => h.value<boolean>(`!!document.querySelector(".bathysphere-l3-sheet")`), "the second sheet");
  await h.push("dialog.closed", { dialogId: "d:2" });
  await h.value(`(${frame}.activeElement?.blur(), true)`);
  await h.push("modal.closed", { plugin: PLUGIN, modalId: "m:2" });
  await h.until(() => h.fake("qamShown()"), "Quick Access once more");
  await h.until(async () => (await focusedInQam()) === "Third", "the first stop has the focus");
  // Quick Access closed and opened again with no dialog between: left to Steam, as its own tabs are
  await h.fake(`qam(false)`);
  await h.value(`(${frame}.activeElement?.blur(), true)`);
  await sleep(300);
  await h.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await h.until(() => h.fake("qamShown()"), "Quick Access reopened");
  await sleep(500);
  assert.notEqual(await focusedInQam(), "Third");
  assert.equal(h.ops("surface.open").length, 1);
  assert.deepEqual(errors, []);
  await ctx.close();
});

test("a Quick Access tab's sheet: its panel (a §6 tree) sends nothing while it is open; a tap outside, hostd's close, Steam taking it down and the instance's close each end it", async () => {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  await ctx.addInitScript("window.__qamInFrame = true");
  const errors: string[] = [];
  const o = await openFakeSteam(ctx, "/routes/library/home", errors);
  const h = o.host;
  h.answers.set("surface.open", () => ({ inst: 8, tree: { type: "panel", children: [{ type: "button", key: "b1", label: "Go", onClick: "h:1" }] }, rev: 1 }));
  await h.injectShim();
  await h.until(() => h.ops("hello").length > 0, "hello");
  assert.match(await h.injectL3({ clstamp: CLSTAMP, bundler: "webpack", pack: testPack("webpack") }), /started/);
  await h.push("l3.mounts", MOUNTS);
  await h.until(() => h.lastHealth("elements"), "elements health");
  const frame = `document.getElementById("qam-frame").contentDocument`;
  const sheet = (): Promise<boolean> => h.value<boolean>(`!!document.querySelector(".fake-modal-layer .bs-layer")`);
  const answers = (): unknown[] => h.ops("dialog.answer").map((m) => m.p);
  const go = (): Promise<unknown> => h.value(`[...${frame}.querySelectorAll(".bs-btn")].find((b) => b.textContent.trim() === "Go")?.click()`);
  await h.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await h.until(() => h.value<boolean>(`!!${frame}.querySelector(".bathysphere-l3-qam-list")`), "the list");
  await h.fake(`focusLabel(${JSON.stringify(QAM_ENTRY)})`);
  await h.fake(`press("A")`);
  await h.until(() => h.value<boolean>(`${frame}.body.innerText.includes("Go")`), "the panel");
  await go();
  await h.until(() => h.ops("ui.event").length === 1, "a press in the panel");
  await h.push("dialog.open", openUrl());
  await h.until(sheet, "the sheet");
  // Quick Access shown again while the sheet is open: the panel stays hidden, and a press in it reaches nothing
  await h.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await sleep(300);
  assert.equal(await h.value<boolean>(`[...${frame}.querySelectorAll(".bs-btn")].some((b) => b.textContent.trim() === "Go" && b.checkVisibility())`), false);
  await go();
  await sleep(300);
  assert.equal(h.ops("ui.event").length, 1);
  assert.equal(await sheet(), true);
  // a tap outside it: its Cancel
  await h.value(`document.querySelector(".fake-modal-layer .fake-modal-position").click()`);
  await h.until(async () => !(await sheet()), "closed by the tap");
  assert.deepEqual(answers(), [{ dialogId: "d:1", value: false }]);
  await h.until(() => h.value<boolean>(`[...${frame}.querySelectorAll(".bs-btn")].some((b) => b.textContent.trim() === "Go" && b.checkVisibility())`), "the panel again");
  await go();
  await h.until(() => h.ops("ui.event").length === 2, "the panel's press again");
  // hostd closes it: no answer
  await h.push("dialog.open", { ...openUrl(), dialogId: "d:2" });
  await h.until(sheet, "the second sheet");
  await h.push("dialog.closed", { dialogId: "d:2" });
  await h.until(async () => !(await sheet()), "closed by hostd");
  // Steam takes it down without its callbacks (a reset of its modals): its Cancel, and the same panel resumes
  await h.push("dialog.open", { ...openUrl(), dialogId: "d:4" });
  await h.until(sheet, "the fourth sheet");
  await h.fake("dropModals()");
  await h.until(() => h.ops("dialog.answer").find((m) => m.p["dialogId"] === "d:4"), "its answer");
  await h.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await h.until(() => h.value<boolean>(`[...${frame}.querySelectorAll(".bs-btn")].some((b) => b.textContent.trim() === "Go" && b.checkVisibility())`), "the panel after the reset");
  assert.equal(h.ops("surface.open").length, 1);
  // the instance closes (Quick Access shown with another tab): the dialog is answered as its Cancel first
  await h.push("dialog.open", { ...openUrl(), dialogId: "d:3", kind: "details" });
  await h.until(sheet, "the third sheet");
  await h.fake(`qam(true, "notifications")`);
  await h.until(() => h.ops("surface.close").length === 1, "the tab's instance closed");
  await h.until(async () => !(await sheet()), "closed with it");
  assert.deepEqual(answers(), [{ dialogId: "d:1", value: false }, { dialogId: "d:4", value: false }, { dialogId: "d:3", value: null }]);
  assert.ok(Number(h.ops("dialog.answer").at(-1)!.id) < Number(h.ops("surface.close").at(-1)!.id));
  assert.deepEqual(errors, []);
  await ctx.close();
});

test("a focus the host makes is no user move, nor one after the plugin's commit; style rewrites at most one per plugin every 100 ms", async () => {
  await start(() => tree(buttons("First", "Second", "Third")));
  await section();
  // A on First, then the plugin focuses Second with that activation: no noActivation focus follows from it
  await host.fake(`focusLabel("button:First")`);
  await host.fake(`press("A")`);
  await host.until(() => events("h:4")[0], "the press");
  await host.push("ref", { ...at, key: "Second", op: "focus" });
  await host.until(async () => (await host.fake("focused()")) === "button:Second", "the plugin's focus");
  await host.push("ref", { ...at, key: "First", op: "focus", noActivation: true });
  await sleep(200);
  assert.equal(await host.fake("focused()"), "button:Second");
  // a key, then the plugin's commit, then Steam moves its focus: not the user's move
  await page.keyboard.press("Shift");
  await host.push("surface.tree", { ...at, tree: tree(buttons("Second", "Third")), rev: 5 });
  await sleep(100);
  await host.fake(`focusLabel("button:Third")`);
  await host.push("ref", { ...at, key: "Second", op: "focus", noActivation: true });
  await sleep(200);
  assert.equal(await host.fake("focused()"), "button:Third");
  // media arriving 25 ms apart: the plugin's host style element is written at most once every 100 ms
  host.answers.set("media.get", async () => (await sleep(25), { mime: "image/png", data: PNG }));
  const before = host.ops("media.get").length;
  await host.push("styles", { plugin: PLUGIN, sheets: [`@scope (${SCOPE}) { ${Array.from({ length: 30 }, (_, i) => `:scope .a${i} { background-image: url("asset:s${i}.png"); }`).join(" ")} }`] });
  await host.value(`(() => { window.__writes = []; const s = document.querySelector('style[data-bathysphere-l3-styles="${PLUGIN}"]'); new MutationObserver(() => window.__writes.push(performance.now())).observe(s, { childList: true, characterData: true, subtree: true }); return true; })()`);
  await host.until(() => host.ops("media.get").length - before === 30, "the media");
  await sleep(400);
  const w = await host.value<number[]>("window.__writes");
  assert.ok(w.length >= 1 && w.every((x, i) => i === 0 || x - w[i - 1]! >= 95), JSON.stringify(w));
  assert.deepEqual(pageErrors, []);
});
