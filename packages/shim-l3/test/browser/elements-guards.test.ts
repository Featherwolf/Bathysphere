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
  // React throws for a textarea with two texts (hostd keeps one): the modal closes
  await host.push("surface.tree", { plugin: PLUGIN, surface: "modal", id: "m:1", tree: confirm([{ key: "p", tag: "textarea", children: [{ key: "pt", text: "a" }, { key: "pu", text: "b" }] }]), rev: 5 });
  await host.until(() => host.ops("surface.close").some((m) => m.p["id"] === "m:1"), "closed through hostd");
  assert.deepEqual(host.ops("surface.close").find((m) => m.p["id"] === "m:1")!.p, { plugin: PLUGIN, surface: "modal", id: "m:1" });
  assert.equal(await host.value<boolean>(`!!document.querySelector('.fake-modal-layer ${SCOPE}')`), false);
  // a slot (Steam may draw one in a root of its own): its own boundary
  const bad = tree({
    key: "bi",
    tag: "ButtonItem",
    props: { onClick: "h:1" },
    children: [{ key: "bit", text: "Save" }, { key: "bi.l", slot: "label", children: [{ key: "x", tag: "textarea", children: [{ key: "xt", text: "a" }, { key: "xu", text: "b" }] }] }],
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
  await host.fake(`press("A")`);
  assert.deepEqual((await host.until(() => host.ops("dialog.answer")[0], "dialog.answer")).p, { dialogId: "d:1", value: false });
  assert.equal(events("h:5").length, 0);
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
  assert.equal(await writes(false, 2), 1, "the push's own write only");
  const w = await writes(true, 3);
  assert.ok(w >= 2 && w < 15, `${w} writes for the push and 30 arrivals`);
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
