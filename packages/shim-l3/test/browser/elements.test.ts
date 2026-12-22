// SPDX-License-Identifier: GPL-2.0-or-later
// The element look in Steam (SPEC §6.8, §6.9, §7.3) on the fake webpack-era page, shim-l3 injected
// over CDP as hostd does, with the shipped packs' `elements` point: the
// point's self-test and health, and a section, a Quick Access panel and modals drawn from element
// trees. Covered: mounts (`contain`, `isolation`, `data-bs-plugin`, a fixed element kept inside),
// plugin CSS (a tree's `style` element and the `styles` push, scoped, with class tokens mapped),
// attributes and inline styles, Steam's components and the host-written ones, a slot in a mount of
// its own, a component that does not resolve drawn as a div, rich text from a `doc`, links through
// `link.open`, host media, password fields as the host line, presses and values as `ui.event` with
// the tree's `rev` (the innermost element only), what the user types kept while it has focus,
// `ui.layout` boxes and `ref` pushes (a focus without an activation only after a user move), and
// modals through Steam's modal manager under a host bar, closed at once by B or a tap outside.
// With BATHYS_EGV_TREES (a directory holding a measurement's delivered.json, as #46 captured
// EnhancedGV's), EnhancedGV's trees are drawn too and a screenshot is taken.
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { after, before, test } from "node:test";
import { fileURLToPath } from "node:url";
import type { Browser, BrowserContext, Page } from "playwright";
import { CLSTAMP, MOUNTS, openFakeSteam, PLUGIN, QAM_ENTRY, QAM_KEY } from "./fakepage";
import type { Hostd } from "./hostd";
import { shippedPack, testPack } from "./packs";

const playwright = require("playwright") as typeof import("playwright");
const PKG = join(dirname(fileURLToPath(import.meta.url)), "..");
const SHOTS = join(PKG, ".test-out");
const SCOPE = `[data-bs-plugin="${PLUGIN}"]`;
/** A 1×1 PNG, the media worker's copy in these tests. */
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

let browser: Browser;
let context: BrowserContext;
let page: Page;
let host: Hostd;
const pageErrors: string[] = [];

before(async () => {
  browser = await playwright.chromium.launch();
  context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  // nothing leaves the test: any other host answers with the 1×1 PNG
  await context.route((u) => u.hostname !== "steamloopback.host", (r) => r.fulfill({ body: Buffer.from(PNG, "base64"), headers: { "content-type": "image/png" } }));
});

after(async () => {
  await browser?.close();
});

type Tree = { type: "elements"; children: unknown[] };

/** A section with what the element look draws, the input's value given. */
function section(value = "Ada"): Tree {
  return {
    type: "elements",
    children: [
      {
        key: "css",
        tag: "style",
        children: [
          {
            key: "css.0",
            text: `@scope (${SCOPE}) { :scope .note { color: rgb(10, 20, 30); } :scope .bs-gamepadDialogClasses-FieldLabel { letter-spacing: 3px; } :scope .fixed { position: fixed; inset: 0; pointer-events: none; } :scope .art { background-image: url("asset:art.png"); } }`,
          },
        ],
      },
      {
        key: "ps",
        tag: "PanelSection",
        props: { title: "Notes" },
        children: [
          {
            key: "row",
            tag: "PanelSectionRow",
            children: [
              {
                key: "bi",
                tag: "ButtonItem",
                props: { layout: "below", onClick: "h:1" },
                children: [
                  { key: "bi.t", text: "Save" },
                  { key: "bi.l", slot: "label", children: [{ key: "bi.ls", tag: "span", props: { class: "note" }, children: [{ key: "bi.lt", text: "Save the note" }] }] },
                ],
              },
            ],
          },
          { key: "tf", tag: "ToggleField", props: { label: "Pinned", checked: false, onChange: "h:2" } },
          {
            key: "dd",
            tag: "DropdownItem",
            props: { label: "Order", rgOptions: [{ data: 0, label: "One" }, { data: 1 }], selectedOption: 0, onChange: "h:3" },
            children: [{ key: "dd.l", slot: "rgOptions/1/label", children: [{ key: "dd.lt", text: "Two" }] }],
          },
          {
            key: "box",
            tag: "Focusable",
            ref: true,
            props: { "flow-children": "row", onCancelButton: "h:10", onGamepadDirection: "h:11" },
            children: [
              { key: "b1", tag: "DialogButton", props: { onClick: "h:4" }, children: [{ key: "b1t", text: "First" }] },
              { key: "b2", tag: "DialogButton", props: { onClick: "h:5" }, children: [{ key: "b2t", text: "Second" }] },
            ],
          },
          {
            key: "card",
            tag: "div",
            props: { class: "note bs-gamepadDialogClasses-FieldLabel bs-achievementClasses-ListTitle art", style: { "background-color": "rgb(1, 2, 3)", "--gap": "4px", "margin-top": "2px" }, onClick: "h:6" },
            children: [
              { key: "inner", tag: "span", props: { id: "bsabc-inner", onClick: "h:7" }, children: [{ key: "it", text: "inner" }] },
              { key: "fx", tag: "div", props: { class: "fixed" } },
            ],
          },
          {
            key: "rich",
            tag: "div",
            props: { class: "desc" },
            doc: {
              v: 1,
              blocks: [
                { t: "p", inl: [{ t: "text", s: "Read " }, { t: "a", href: "https://example.com/x", inl: [{ t: "text", s: "more" }] }] },
                { t: "h", level: 2, inl: [{ t: "text", s: "Heading" }] },
                { t: "ul", items: [[{ t: "p", inl: [{ t: "text", s: "one" }] }], [{ t: "p", inl: [{ t: "text", s: "two" }] }, { t: "p", inl: [{ t: "text", s: "more" }] }]] },
                // a clip of a centred heading (10 Million Pixels' About): centred, as on Decky
                { t: "clip", sources: [{ url: "https://video.akamai.steamstatic.com/c.webm" }], align: "center" },
              ],
            },
          },
          { key: "link", tag: "a", props: { href: "https://example.com/y" }, children: [{ key: "lt", text: "a link" }] },
          { key: "name", tag: "input", props: { value, onChange: "h:8" } },
          { key: "pw", tag: "input", props: { type: "password" } },
          { key: "tfp", tag: "TextField", props: { label: "Key", bIsPassword: true } },
          { key: "scroller", tag: "div", ref: true, props: { style: { height: "20px", overflow: "auto" } }, children: [{ key: "sc", tag: "div", props: { style: { height: "100px" } } }] },
          { key: "tabs", tag: "Tabs", children: [{ key: "tabs.t", text: "tab content" }] },
          { key: "img", tag: "img", props: { src: "asset:icon.png", alt: "icon" } },
          { key: "v1", tag: "video", props: { src: "https://video.akamai.steamstatic.com/a.webm", muted: "", poster: "asset:poster.png" } },
          { key: "v2", tag: "video", props: { src: "https://video.example.com/b.webm" } },
          { key: "au", tag: "audio", props: { src: "https://audio.example.com/c.ogg" } },
          { key: "form", tag: "form", props: { onSubmit: "h:12" }, children: [{ key: "fb", tag: "button", props: { type: "submit" }, children: [{ key: "fbt", text: "Send" }] }] },
          { key: "move", tag: "div", props: { class: "move", onMouseMove: "h:13" }, children: [{ key: "mt", text: "move here" }] },
          { key: "evil", tag: "script", children: [{ key: "evt", text: "window.__pwned = 1" }] },
          { key: "evil2", tag: "div", props: { onclick: "window.__pwned = 2", dangerouslySetInnerHTML: { __html: "<b class=pwned>x</b>" }, formaction: "javascript:void 0", "data-bathysphere-x": "" } },
          {
            key: "svg",
            tag: "svg",
            props: { viewBox: "0 0 10 10", width: 10, height: 10, "stroke-width": "2" },
            children: [{ key: "path", tag: "path", props: { d: "M0 0L10 10", stroke: "currentColor" } }],
          },
        ],
      },
    ],
  };
}

async function start(pack: unknown = testPack("webpack"), tree: () => unknown = () => section()): Promise<void> {
  await page?.close().catch(() => undefined);
  const o = await openFakeSteam(context, "/routes/library/home", pageErrors);
  page = o.page;
  host = o.host;
  let rev = 1;
  host.answers.set("surface.open", () => ({ inst: 7, tree: tree(), rev: rev++ }));
  host.answers.set("media.get", () => ({ mime: "image/png", data: PNG }));
  await host.injectShim();
  await host.until(() => host.ops("hello").length > 0, "hello");
  assert.match(await host.injectL3({ clstamp: CLSTAMP, bundler: "webpack", pack }), /started/);
  await host.push("l3.mounts", MOUNTS);
}

/** Open the game page and wait for the section's mount. */
async function section0(): Promise<void> {
  await host.until(() => host.lastHealth("elements"), "elements health");
  await host.fake(`navigate("/routes/library/app/570")`);
  await host.until(() => host.value<boolean>(`!!document.querySelector('${SCOPE}')?.textContent.includes("Save the note")`), "the section's element tree");
}

const events = (handler: string): Record<string, unknown>[] => host.ops("ui.event").filter((m) => m.p["handler"] === handler).map((m) => m.p);
const at = { plugin: PLUGIN, surface: "gamePageSection", id: "notes", inst: 7 };

test("the shipped packs hold the elements point", () => {
  for (const era of ["webpack", "vite"] as const) assert.ok((shippedPack(era) as { points: Record<string, unknown> }).points["elements"], era);
});

test("the elements point: its self-test passes and health names what draws as a div and the maps left as written", async () => {
  await start();
  const h = await host.until(() => host.lastHealth("elements"), "elements health");
  assert.equal(h["ok"], true, JSON.stringify(h));
  assert.match(String(h["reason"]), /drawn as a div: .*SliderField.*SidebarNavigation/);
  assert.match(String(h["reason"]), /class tokens as written: .*gamepadSliderClasses/);
  assert.doesNotMatch(String(h["reason"]), /ToggleField|DropdownItem|Tabs|gamepadDialogClasses|quickAccessControlsClasses|staticClasses/);
  // the hidden test mount and its style are gone
  assert.equal(await host.value<number>(`document.querySelectorAll('[data-bs-plugin="bathysphere.selftest"]').length`), 0);
  assert.equal((await host.until(() => host.lastHealth("resolver"), "resolver"))["ok"], true);
});

test("a section's element tree: mounts, CSS, attributes, components, slots, rich text and media", async () => {
  await start();
  await section0();
  // the mount: a host element confined inline with !important, around the plugin's element
  const mount = await host.value<{ contain: string; ci: string; isolation: string; ii: string; inner: string }>(`(() => {
    const m = document.querySelector("[data-bathysphere-l3-mount]");
    return { contain: m.style.getPropertyValue("contain"), ci: m.style.getPropertyPriority("contain"), isolation: m.style.getPropertyValue("isolation"), ii: m.style.getPropertyPriority("isolation"), inner: m.firstElementChild.getAttribute("data-bs-plugin") };
  })()`);
  assert.deepEqual(mount, { contain: "layout paint", ci: "important", isolation: "isolate", ii: "important", inner: PLUGIN });
  // the tree's CSS styles its elements only: a .note beside the mount keeps its colour
  const css = await host.value<{ inside: string; beside: string; spacing: string; cls: string; bg: string; gap: string; margin: string }>(`(() => {
    const beside = document.body.appendChild(Object.assign(document.createElement("i"), { className: "note" }));
    const card = document.querySelector('${SCOPE} .note[class*="_fakeFieldLabel"]');
    const s = getComputedStyle(card);
    const out = { inside: s.color, beside: getComputedStyle(beside).color, spacing: s.letterSpacing, cls: card.className, bg: s.backgroundColor, gap: card.style.getPropertyValue("--gap"), margin: s.marginTop };
    beside.remove();
    return out;
  })()`);
  assert.equal(css.inside, "rgb(10, 20, 30)");
  assert.notEqual(css.beside, "rgb(10, 20, 30)");
  // the class map's token became Steam's class, in the class and in the CSS; an unmapped one stays
  assert.equal(css.cls, "note _fakeFieldLabel bs-achievementClasses-ListTitle art");
  assert.equal(css.spacing, "3px");
  assert.deepEqual([css.bg, css.gap, css.margin], ["rgb(1, 2, 3)", "4px", "2px"]);
  // a fixed element stays in its mount
  const inside = await host.value<boolean>(`(() => {
    const m = document.querySelector("[data-bathysphere-l3-mount]").getBoundingClientRect();
    const f = document.querySelector('${SCOPE} .fixed').getBoundingClientRect();
    return f.width > 0 && f.left >= m.left && f.top >= m.top && f.right <= m.right && f.bottom <= m.bottom;
  })()`);
  assert.equal(inside, true);
  const shown = await host.value<Record<string, unknown>>(`(() => {
    const p = document.querySelector('${SCOPE}');
    return {
      title: p.querySelector("._fakePanelSectionTitle")?.textContent,
      row: !!p.querySelector("._fakePanelSectionRow ._fakeFieldLabel [data-bs-plugin] .note"),
      slots: p.querySelectorAll("[data-bathysphere-l3-mount]").length,
      tabs: [...p.querySelectorAll("div")].some((d) => d.textContent === "tab content" && !d.children.length),
      pw: p.textContent.split("Enter this in Bathysphere Home").length - 1 === 2 && !p.querySelector('input[type="password"], .TextField'),
      rich: [p.querySelector(".desc p")?.textContent, p.querySelector(".desc h2")?.textContent, !!p.querySelector(".desc [tabindex]"), p.querySelector(".desc video")?.parentElement?.style.textAlign],
      // a one-paragraph item is its text (a p would start below the marker); a longer one keeps its paragraphs
      items: [...p.querySelectorAll(".desc li")].map((li) => [li.querySelectorAll("p").length, li.textContent]),
      hrefs: [...p.querySelectorAll("a")].map((a) => a.getAttribute("href")),
      svg: [p.querySelector("svg")?.getAttribute("viewBox"), p.querySelector("svg")?.getAttribute("stroke-width")],
      id: p.querySelector("span[id]")?.id,
    };
  })()`);
  assert.deepEqual(shown, {
    title: "Notes",
    row: true,
    slots: 1,
    tabs: true,
    pw: true,
    rich: ["Read more", "Heading", true, "center"],
    items: [
      [0, "one"],
      [2, "twomore"],
    ],
    hrefs: [null, null],
    svg: ["0 0 10 10", "2"],
    id: "bsabc-inner",
  });
  // no script sink, no on* string, no HTML sink; a video plays only @steam-media, muted as delivered, and no other
  // element loads a URL of its own
  const safe = await host.value<Record<string, unknown>>(`(() => {
    const p = document.querySelector('${SCOPE}');
    const v = [...p.querySelectorAll("video")];
    return { script: p.querySelectorAll("script").length, pwned: window.__pwned ?? null, html: !!p.querySelector(".pwned"), attrs: [...p.querySelectorAll("[onclick], [formaction], audio[src], [data-bathysphere-x]")].length, srcs: v.map((x) => x.getAttribute("src")), muted: v[0].muted };
  })()`);
  assert.deepEqual(safe, { script: 0, pwned: null, html: false, attrs: 0, srcs: ["https://video.akamai.steamstatic.com/c.webm", "https://video.akamai.steamstatic.com/a.webm", null], muted: true });
  // host media: the image and the CSS url() get the media worker's blob: URLs
  await host.until(() => host.value<boolean>(`(document.querySelector('${SCOPE} img')?.src ?? "").startsWith("blob:") && getComputedStyle(document.querySelector('${SCOPE} .art')).backgroundImage.includes("blob:")`), "host media");
  assert.deepEqual(host.ops("media.get").map((m) => m.p["url"]).sort(), ["asset:art.png", "asset:icon.png", "asset:poster.png"]);
  await page.screenshot({ path: join(SHOTS, "elements-section.png") });
  assert.deepEqual(pageErrors, []);
});

test("a video whose src is a DASH manifest on @steam-media plays through the renderer's player; another host plays nothing", async () => {
  const dir = join(dirname(fileURLToPath(import.meta.url)), "../../renderer/test/media/dash");
  const served: string[] = [];
  await context.route((u) => u.pathname.startsWith("/store_trailers/"), (r) => {
    const name = new URL(r.request().url()).pathname.split("/").pop()!;
    served.push(name);
    return r.fulfill({ body: readFileSync(join(dir, name)), headers: { "content-type": name.endsWith(".mpd") ? "application/dash+xml" : "video/mp4" } });
  });
  await start();
  await section0();
  const mpd = (host: string) => ({ tag: "video", props: { src: `https://${host}/store_trailers/1/trailer.mpd`, muted: "", poster: "asset:poster.png" } });
  await host.push("surface.tree", { ...at, tree: { type: "elements", children: [{ key: "d1", ...mpd("video.akamai.steamstatic.com") }, { key: "d2", ...mpd("video.example.com") }] }, rev: 9 });
  const srcs = () => host.value<(string | null)[]>(`[...document.querySelectorAll('${SCOPE} video')].map((v) => v.getAttribute("src"))`);
  await host.until(async () => (await srcs())[0]?.startsWith("blob:"), "the manifest attached through MediaSource");
  assert.equal((await srcs())[1], null, "a manifest on another host is not fetched");
  assert.ok(served.includes("trailer.mpd") && served.some((n) => n.startsWith("init-")), served.join());
  await host.push("surface.tree", { ...at, tree: { type: "elements", children: [] }, rev: 10 });
  await host.until(async () => (await srcs()).length === 0, "the video gone");
  assert.deepEqual(pageErrors, []);
});

test("a DASH video whose manifest changes while the first still loads plays the second, and the first never takes it over", async () => {
  const dir = join(dirname(fileURLToPath(import.meta.url)), "../../renderer/test/media/dash");
  await context.route((u) => u.pathname.startsWith("/slow_trailers/") || u.pathname.startsWith("/store_trailers/"), async (r) => {
    const path = new URL(r.request().url()).pathname;
    const name = path.split("/").pop()!;
    if (path.startsWith("/slow_trailers/") && name.endsWith(".mpd")) await new Promise((go) => setTimeout(go, 1500));
    return r.fulfill({ body: readFileSync(join(dir, name)), headers: { "content-type": name.endsWith(".mpd") ? "application/dash+xml" : "video/mp4" } });
  });
  await start();
  await section0();
  const tree = (path: string, rev: number) => ({ ...at, rev, tree: { type: "elements", children: [{ key: "d", tag: "video", props: { src: `https://video.akamai.steamstatic.com/${path}/1/trailer.mpd`, muted: "" } }] } });
  await host.push("surface.tree", tree("slow_trailers", 9));
  await page.waitForTimeout(300);
  await host.push("surface.tree", tree("store_trailers", 10));
  const state = () => host.value<{ src: string | null; ready: number }>(`(() => { const v = document.querySelector('${SCOPE} video'); return { src: v?.getAttribute("src") ?? null, ready: v?.readyState ?? -1 }; })()`);
  await host.until(async () => (await state()).ready >= 1, "the second manifest's video has its metadata");
  const first = await state();
  await page.waitForTimeout(2000);
  assert.deepEqual(await state().then((x) => x.src), first.src, "the slow first manifest, answered later, changed nothing");
  assert.ok((await state()).ready >= 1);
  assert.deepEqual(pageErrors, []);
});

test("presses and values: ui.event with the tree's rev, the innermost element only, links through link.open", async () => {
  await start();
  await section0();
  // Steam's components join Steam's focus tree: A on the button item, the toggle, a drop-down option
  assert.equal(await host.fake(`focusLabel("button:Save")`), true);
  await host.fake(`press("A")`);
  assert.deepEqual(await host.until(() => events("h:1")[0], "ButtonItem"), { ...at, handler: "h:1", rev: 1 });
  assert.equal(await host.fake(`focusLabel("toggle:ToggleControl")`), true);
  await host.fake(`press("A")`);
  assert.deepEqual(await host.until(() => events("h:2")[0], "ToggleField"), { ...at, handler: "h:2", value: true, rev: 1 });
  assert.equal(await host.fake(`focusLabel("dropdown")`), true);
  await host.fake(`press("A")`);
  await host.until(() => host.value<boolean>(`document.querySelector(".fake-dropdown-menu")?.textContent === "OneTwo"`), "the options, the second's label from its slot");
  assert.equal(await host.fake(`focusLabel("option:1")`), true);
  await host.fake(`press("A")`);
  assert.deepEqual(await host.until(() => events("h:3")[0], "Dropdown"), { ...at, handler: "h:3", value: { data: 1 }, rev: 1 });
  // a click on the inner span: its handler only, cut down to the event's fields
  await page.click(`${SCOPE} #bsabc-inner`);
  const click = await host.until(() => events("h:7")[0], "the inner click");
  assert.equal((click["value"] as Record<string, unknown>)["type"], "click");
  assert.deepEqual(Object.keys(click["value"] as object).sort(), ["altKey", "button", "clientX", "clientY", "ctrlKey", "scrollLeft", "scrollTop", "shiftKey", "type"]);
  assert.equal(events("h:6").length, 0, "the card's handler is the stand-ins' to bubble to");
  // links: never an href, a click sends link.open (an `a` element and a rich-text link)
  await page.click(`${SCOPE} a:not([role])`);
  await page.click(`${SCOPE} .desc a`);
  await host.until(() => host.ops("link.open").length === 2, "link.open");
  assert.deepEqual(host.ops("link.open").map((m) => m.p), [{ ...at, href: "https://example.com/y" }, { ...at, href: "https://example.com/x" }]);
  // a newer tree: presses carry its rev
  await host.push("surface.tree", { ...at, tree: section("Ann"), rev: 5 });
  await host.until(() => host.value<boolean>(`document.querySelector('${SCOPE} input').value === "Ann"`), "the newer tree");
  await host.fake(`focusLabel("button:First")`);
  await host.fake(`press("A")`);
  assert.equal((await host.until(() => events("h:4")[0], "First"))["rev"], 5);
  // a form submits nothing (the page stays), its onSubmit is the plugin's
  await page.click(`${SCOPE} form button`);
  await host.until(() => events("h:12")[0], "onSubmit");
  assert.equal(await host.value<number>("window.__fakeRuns"), 1);
  // moves at most 10 a second per element, the latest wins
  await host.value(`(() => { const el = document.querySelector('${SCOPE} .move'); for (let i = 0; i < 20; i++) el.dispatchEvent(new MouseEvent("mousemove", { bubbles: true, clientX: i })); return true; })()`);
  await new Promise((r) => setTimeout(r, 300));
  assert.deepEqual(events("h:13").map((e) => (e["value"] as Record<string, unknown>)["clientX"]), [0, 19]);
  // B and the D-pad stay the host's: the Focusable's onGamepadDirection and onCancelButton never run
  // (B, left unused, goes back from the game page as on Steam's own pages)
  await host.fake(`press("RIGHT")`);
  assert.equal(await host.fake("focused()"), "button:Second");
  await host.fake(`press("B")`);
  await host.until(() => host.ops("surface.close").some((m) => m.p["surface"] === "gamePageSection"), "back from the game page");
  assert.equal(events("h:10").length + events("h:11").length, 0);
  assert.deepEqual(pageErrors, []);
});

test("what the user types stays while the field has focus; a newer tree's value comes when it leaves", async () => {
  await start();
  await section0();
  await page.focus(`${SCOPE} input`);
  await page.keyboard.type("Bo");
  const last = await host.until(() => events("h:8").at(-1), "onChange");
  assert.deepEqual(last["value"], { type: "change", target: { value: "AdaBo", checked: false }, scrollLeft: 0, scrollTop: 0 });
  // the plugin's tree still says "Ada": kept while focused
  await host.push("surface.tree", { ...at, tree: section("Ada"), rev: 2 });
  await new Promise((r) => setTimeout(r, 100));
  assert.equal(await host.value<string>(`document.querySelector('${SCOPE} input').value`), "AdaBo");
  await page.focus(`${SCOPE} [data-label="button:First"]`);
  await host.until(() => host.value<boolean>(`document.querySelector('${SCOPE} input').value === "Ada"`), "the tree's value after blur");
  assert.deepEqual(pageErrors, []);
});

test("refs: ui.layout reports the boxes of a node with ref and its element children; ref pushes run on them", async () => {
  await start();
  await section0();
  const layout = await host.until(() => host.ops("ui.layout").find((m) => (m.p["boxes"] as Record<string, unknown>)["b2"]), "ui.layout");
  assert.deepEqual(Object.keys(layout.p["boxes"] as object).sort(), ["b1", "b2", "box", "sc", "scroller"]);
  assert.deepEqual([layout.p["plugin"], layout.p["surface"], layout.p["id"], layout.p["inst"], layout.p["layer"]], [PLUGIN, "gamePageSection", "notes", 7, null]);
  assert.deepEqual(layout.p["view"], { w: 1280, h: 800 });
  const [b1, b2] = [(layout.p["boxes"] as Record<string, number[]>)["b1"]!, (layout.p["boxes"] as Record<string, number[]>)["b2"]!];
  assert.equal(b1.length, 8);
  // from the mount's top left: the second button below the first
  assert.ok(b2[1]! > b1[1]! && b1[1]! > 0 && b1[2]! > 0, JSON.stringify([b1, b2]));
  // a box changes: a scroll, a resize
  const box = (key: string): number[] | undefined => {
    const m = host.ops("ui.layout").filter((x) => (x.p["boxes"] as Record<string, unknown>)[key]).at(-1);
    return m ? (m.p["boxes"] as Record<string, number[]>)[key] : undefined;
  };
  await new Promise((r) => setTimeout(r, 300)); // the first reports are in
  await host.value(`document.querySelector('${SCOPE} [style*="overflow"]').scrollTop = 30, true`);
  await host.until(() => box("scroller")?.[5] === 30, "the scroll");
  await host.value(`document.querySelector('${SCOPE} [style*="overflow"]').style.height = "40px", true`);
  await host.until(() => box("scroller")?.[3] === 40, "the resize");
  // focus with an activation
  await host.push("ref", { ...at, key: "b2", op: "focus" });
  await host.until(async () => (await host.fake("focused()")) === "button:Second", "focused by ref");
  // without one: only as the one focus after a user move of Steam's focus in the mount
  await host.fake(`press("LEFT")`);
  assert.equal(await host.fake("focused()"), "button:First");
  await host.push("ref", { ...at, key: "b2", op: "focus", noActivation: true });
  await host.until(async () => (await host.fake("focused()")) === "button:Second", "the one focus the move allows");
  await host.push("ref", { ...at, key: "b1", op: "focus", noActivation: true });
  await new Promise((r) => setTimeout(r, 100));
  assert.equal(await host.fake("focused()"), "button:Second", "a second one is dropped");
  // nor one after a user move that took Steam's focus out of the mount
  await host.fake(`focusLabel("play")`);
  await host.fake(`press("RIGHT")`);
  assert.equal(await host.fake("focused()"), "settings");
  await host.push("ref", { ...at, key: "b1", op: "focus", noActivation: true });
  await new Promise((r) => setTimeout(r, 100));
  assert.equal(await host.fake("focused()"), "settings");
  await host.push("ref", { ...at, key: "box", op: "scrollIntoView", args: { block: "center" } });
  assert.deepEqual(pageErrors, []);
});

test("refs: a report holds at most 2,000 boxes; the boxes it left out come in the next", async () => {
  const many = { type: "elements", children: [{ key: "list", tag: "div", ref: true, children: Array.from({ length: 2100 }, (_, i) => ({ key: `i${i}`, tag: "i", children: [{ key: `t${i}`, text: "." }] })) }] };
  await start(testPack("webpack"), () => many);
  await host.until(() => host.lastHealth("elements"), "elements health");
  await host.fake(`navigate("/routes/library/app/570")`);
  await host.until(() => {
    const seen = new Set(host.ops("ui.layout").flatMap((m) => Object.keys(m.p["boxes"] as object)));
    return seen.size === 2101;
  }, "every box, over two reports");
  const sizes = host.ops("ui.layout").map((m) => Object.keys(m.p["boxes"] as object).length);
  assert.equal(sizes[0], 2000);
  assert.ok(sizes.every((n) => n <= 2000), JSON.stringify(sizes));
  // every box moves (a transform: no resize, only the commit): 2,000 in one report, the rest in the next
  await new Promise((r) => setTimeout(r, 300));
  const from = host.ops("ui.layout").length;
  const moved = { ...many.children[0]!, props: { style: { transform: "translateY(5px)" } } };
  await host.push("surface.tree", { plugin: PLUGIN, surface: "gamePageSection", id: "notes", inst: 7, rev: 2, tree: { type: "elements", children: [moved] } });
  await host.until(() => {
    const later = host.ops("ui.layout").slice(from).flatMap((m) => Object.keys(m.p["boxes"] as object));
    return new Set(later).size === 2101;
  }, "every moved box, over two reports");
  assert.deepEqual(pageErrors, []);
});

test("a host dialog of an element-tree instance (openUrl's sheet) shows over it, and its answer goes back", async () => {
  await start();
  await section0();
  await host.push("dialog.open", { dialogId: "d:1", plugin: PLUGIN, pluginName: "Notes", kind: "confirm", title: "Open?", body: "example.com", ok: "Open", cancel: "Close" });
  await host.until(() => host.value<boolean>(`!!document.querySelector(".bs-layer")?.textContent.includes("Open?")`), "the dialog");
  await page.screenshot({ path: join(SHOTS, "elements-dialog.png") });
  // Steam's focus moved into it, on its first focus: the confirm's OK (§5.3), not its text above
  await host.until(async () => (await host.fake("focused()")) === "bathysphere-l3-slot", "Steam's focus in it");
  assert.equal(await host.value<string>(`document.querySelector(".bs-layer .bs-focused")?.textContent`), "Open");
  await host.fake(`press("A")`);
  assert.deepEqual((await host.until(() => host.ops("dialog.answer")[0], "dialog.answer")).p, { dialogId: "d:1", value: true });
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector(".bs-layer")`)), "the dialog closed");
  assert.equal(await host.value<boolean>(`!!document.querySelector('${SCOPE}')`), true);
  assert.deepEqual(pageErrors, []);
});

test("a destructive host dialog of an element-tree instance starts on Cancel in Steam (§5.3)", async () => {
  await start();
  await section0();
  await host.push("dialog.open", { dialogId: "d:2", plugin: PLUGIN, pluginName: "Notes", kind: "confirm", title: "Delete?", body: "Gone for good.", ok: "Delete", destructive: true });
  await host.until(() => host.value<boolean>(`!!document.querySelector(".bs-layer")?.textContent.includes("Delete?")`), "the dialog");
  await host.until(async () => (await host.fake("focused()")) === "bathysphere-l3-slot", "Steam's focus in it");
  assert.equal(await host.value<string>(`document.querySelector(".bs-layer .bs-focused")?.textContent`), "Cancel");
  await host.fake(`press("A")`);
  assert.deepEqual((await host.until(() => host.ops("dialog.answer")[0], "dialog.answer")).p, { dialogId: "d:2", value: false });
  assert.deepEqual(pageErrors, []);
});

test("a failed self-test pauses the element look: health names it, and §6 trees are drawn", async () => {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  await ctx.addInitScript("delete HTMLElement.prototype.showPopover");
  const errors: string[] = [];
  const o = await openFakeSteam(ctx, "/routes/library/home", errors);
  await o.host.injectShim();
  await o.host.until(() => o.host.ops("hello").length > 0, "hello");
  await o.host.injectL3({ clstamp: CLSTAMP, bundler: "webpack", pack: testPack("webpack") });
  await o.host.push("l3.mounts", MOUNTS);
  const h = await o.host.until(() => o.host.lastHealth("elements"), "elements health");
  assert.deepEqual(h, { point: "elements", ok: false, reason: "the Popover API or inert is missing" });
  assert.equal((await o.host.until(() => o.host.lastHealth("gamePage"), "gamePage"))["ok"], true, "no other point pauses");
  await o.host.fake(`navigate("/routes/library/app/570")`);
  await o.host.until(() => o.host.value<boolean>(`!!document.querySelector("[data-bathysphere-l3-gamepage]")?.textContent.includes("Section notes")`), "a §6 tree");
  assert.deepEqual(errors, []);
  await ctx.close();
});

test("Tabs: Steam's tabbed page, its titles and contents in slots, its titles never translated; without a tab, a div", async () => {
  const tab = (id: string, i: number): unknown[] => [
    { key: `t${i}`, slot: `tabs/${i}/title`, children: [{ key: `t${i}b`, tag: "b", children: [{ key: `t${i}t`, text: `Title ${id}` }] }] },
    { key: `c${i}`, slot: `tabs/${i}/content`, children: [{ key: `c${i}t`, text: `Content ${id}` }] },
  ];
  const tabs = (active: string): unknown => ({ key: "tb", tag: "Tabs", props: { activeTab: active, onShowTab: "h:60", tabs: [{ id: "one" }, { id: "two" }, { id: "three", title: "#Three" }] }, children: [...tab("one", 0), ...tab("two", 1)] });
  await start(undefined, () => ({ type: "elements", children: [tabs("one"), { key: "mute", tag: "Tabs", props: { tabs: [{ id: "x", title: "X" }, { id: "quiet", title: "Quiet" }] } }, { key: "none", tag: "Tabs", props: { tabs: [] }, children: [{ key: "nt", text: "Save the note" }] }] }));
  await section0();
  const shown = (): Promise<string> => host.value<string>(`[...document.querySelector('${SCOPE} .fake-tabs').children].map((e) => e.textContent).join("|")`);
  assert.equal(await shown(), "Title one|Title two|#Three|oneContent one");
  await host.fake(`focusLabel("tab:two")`);
  await host.fake(`press("A")`);
  assert.equal((await host.until(() => events("h:60")[0], "onShowTab"))["value"], "two");
  // tabs without an onShowTab: a press does nothing (page errors are checked below)
  await host.fake(`focusLabel("tab:quiet")`);
  await host.fake(`press("A")`);
  await host.push("surface.tree", { ...at, tree: { type: "elements", children: [tabs("two")] }, rev: 9 });
  await host.until(async () => (await shown()).endsWith("twoContent two"), "the second tab's content");
  assert.deepEqual(pageErrors, []);
});

test("a route page: a percentage height fills the page below the bar, and a taller tree scrolls", async () => {
  const tree = (height: string): Tree => ({ type: "elements", children: [{ key: "p", tag: "div", props: { class: "fill", style: { "margin-top": "40px", height } } }] });
  await start(undefined, () => tree("calc(100% - 40px)"));
  await host.until(() => host.lastHealth("elements"), "elements health");
  await host.push("l3.mounts", { points: [...MOUNTS.points, { plugin: PLUGIN, pluginName: "Notes", point: "route", id: "board", title: "Board" }] });
  await host.push("route.open", { plugin: PLUGIN, id: "board" });
  const boxes = (): Promise<number[] | null> =>
    host.value(`(() => {
      const b = document.querySelector(".bathysphere-l3-route-body"), f = b?.querySelector('${SCOPE} .fill');
      return f && [b.clientHeight, b.scrollHeight, f.getBoundingClientRect().height];
    })()`);
  const [client, scroll, fill] = (await host.until(boxes, "the page's tree"))!;
  // (the body's padding is 16 px above and below)
  assert.deepEqual([scroll, fill], [client, client! - 32 - 40]);
  // a host dialog lies over the tree and adds nothing to scroll to
  await host.push("dialog.open", { dialogId: "d:1", plugin: PLUGIN, pluginName: "Notes", kind: "confirm", title: "Open?", body: "example.com", ok: "Open", cancel: "Close" });
  await host.until(() => host.value<boolean>(`!!document.querySelector(".bs-layer")?.textContent.includes("Open?")`), "the dialog");
  assert.deepEqual(await boxes(), [client, client, fill]);
  await host.push("surface.tree", { plugin: PLUGIN, surface: "route", id: "board", inst: 7, tree: tree("2000px"), rev: 9 });
  await host.until(async () => (await boxes())?.[1] === 2000 + 40 + 32, "the taller tree scrolls");
  assert.deepEqual(pageErrors, []);
});

test("a main-window tree's slot, a Quick Access tab's modal's too, is not drawn where Steam puts it in another window (a menu of its own)", async () => {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  await ctx.addInitScript("window.__menuInFrame = true");
  const errors: string[] = [];
  const o = await openFakeSteam(ctx, "/routes/library/home", errors);
  const h = o.host;
  h.answers.set("surface.open", () => ({ inst: 7, tree: section(), rev: 1 }));
  h.answers.set("media.get", () => ({ mime: "image/png", data: PNG }));
  await h.injectShim();
  await h.until(() => h.ops("hello").length > 0, "hello");
  await h.injectL3({ clstamp: CLSTAMP, bundler: "webpack", pack: testPack("webpack") });
  await h.push("l3.mounts", MOUNTS);
  await h.until(() => h.lastHealth("elements"), "elements health");
  await h.fake(`navigate("/routes/library/app/570")`);
  await h.until(() => h.value<boolean>(`!!document.querySelector('${SCOPE}')?.textContent.includes("Save the note")`), "the section");
  await h.fake(`focusLabel("dropdown")`);
  await h.fake(`press("A")`);
  const menu = await h.until(() => h.value<string | null>(`document.getElementById("qam-frame")?.contentDocument?.querySelector(".fake-dropdown-menu")?.innerHTML ?? null`), "the menu in the frame");
  // the plain label is there; the slot's mount is, empty
  assert.match(menu, /One/);
  assert.doesNotMatch(menu, /Two/);
  assert.match(menu, /data-bathysphere-l3-mount/);
  await h.fake(`navigate("/routes/library/home")`);
  await h.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await h.until(() => h.value<boolean>(`!!document.querySelector(".bathysphere-l3-qam-list")`), "the list");
  await h.fake(`focusLabel(${JSON.stringify(QAM_ENTRY)})`);
  await h.fake(`press("A")`);
  await h.until(() => h.value<boolean>(`!!document.querySelector('#qam-view ${SCOPE}')`), "the tab's tree");
  const dropdown = { key: "dd", tag: "DropdownItem", props: { label: "Order", rgOptions: [{ data: 1, label: "One" }, { data: 2 }], selectedOption: 1 }, children: [{ key: "dl", slot: "rgOptions/1/label", children: [{ key: "dt", text: "Two" }] }] };
  await h.push("modal.open", { plugin: PLUGIN, surface: "quickAccessTab", id: "qam", inst: 7, pluginName: "Notes", modalId: "m:1", tree: { type: "elements", children: [{ key: "mr", tag: "ModalRoot", children: [dropdown] }] }, rev: 2 });
  await h.until(() => h.value<boolean>(`!!document.querySelector('.fake-modal-dialog [data-label="dropdown"]')`), "the modal");
  await h.value(`document.querySelector('.fake-modal-dialog [data-label="dropdown"]').focus()`);
  await h.fake(`press("A")`);
  const own = await h.until(() => h.value<string | null>(`document.getElementById("qam-frame")?.contentDocument?.querySelector(".fake-dropdown-menu")?.innerHTML ?? null`), "the modal's menu in the frame");
  assert.match(own, /One/);
  assert.doesNotMatch(own, /Two/);
  assert.deepEqual(errors, []);
  await ctx.close();
});

test("plugin CSS: the styles push is in each document that holds a mount, scoped, until the last mount leaves", async () => {
  await start();
  await section0();
  await host.push("styles", { plugin: PLUGIN, sheets: [`@scope (${SCOPE}) { :scope .desc { color: rgb(5, 6, 7); } }`] });
  await host.until(() => host.value<boolean>(`getComputedStyle(document.querySelector('${SCOPE} .desc')).color === "rgb(5, 6, 7)"`), "the pushed sheet applies");
  assert.equal(await host.value<number>(`document.querySelectorAll('style[data-bathysphere-l3-styles="${PLUGIN}"]').length`), 1);
  await host.fake(`navigate("/routes/library/home")`);
  await host.until(async () => (await host.value<number>(`document.querySelectorAll('style[data-bathysphere-l3-styles]').length`)) === 0, "gone with the last mount");
  assert.deepEqual(pageErrors, []);
});

test("Quick Access: an element tree in the panel, B it leaves unused goes back to the list", async () => {
  await start();
  await host.until(() => host.lastHealth("elements"), "elements health");
  await host.until(async () => (await host.fake("qam(true)"), host.lastHealth("quickAccessTab")), "qam health");
  await host.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await host.until(() => host.value<boolean>(`!!document.querySelector(".bathysphere-l3-qam-list")`), "the list");
  await host.fake(`focusLabel(${JSON.stringify(QAM_ENTRY)})`);
  await host.fake(`press("A")`);
  await host.until(() => host.value<boolean>(`!!document.querySelector('.qam-panel ${SCOPE}')?.textContent.includes("Pinned")`), "the panel's element tree");
  await host.until(async () => String(await host.fake("focused()")).startsWith("button:"), "focus moved into the panel");
  await page.screenshot({ path: join(SHOTS, "elements-qam.png") });
  await host.fake(`press("B")`);
  await host.until(() => host.ops("surface.close").some((m) => m.p["surface"] === "quickAccessTab"), "B went back");
  await host.until(async () => (await host.fake("focused()")) === QAM_ENTRY, "focus on the entry");
  assert.deepEqual(pageErrors, []);
});

test("Quick Access: a host dialog over the panel is drawn whole, in a Steam modal of the main window, not in the part the tree fills", async () => {
  await start();
  await host.until(() => host.lastHealth("elements"), "elements health");
  await host.until(async () => (await host.fake("qam(true)"), host.lastHealth("quickAccessTab")), "qam health");
  await host.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await host.until(() => host.value<boolean>(`!!document.querySelector(".bathysphere-l3-qam-list")`), "the list");
  await host.fake(`focusLabel(${JSON.stringify(QAM_ENTRY)})`);
  await host.fake(`press("A")`);
  await host.until(() => host.value<boolean>(`!!document.querySelector('.qam-panel ${SCOPE}')?.textContent.includes("Pinned")`), "the panel's element tree");
  // Steam's Chromium gives a size container layout containment, which keeps a fixed layer inside it
  await host.value(`(() => { const s = document.createElement("style"); s.textContent = ".bs-root { contain: layout; }"; document.head.append(s); return 1; })()`);
  await host.push("dialog.open", { dialogId: "d:3", plugin: PLUGIN, pluginName: "Notes", kind: "confirm", title: "Delete shader cache?", body: "Notes will delete the shader cache of 1 game.", lines: ["Portal 2: 2.5 MB"], ok: "Delete", destructive: true });
  await host.until(() => host.value<boolean>(`!!document.querySelector(".bs-sheet")`), "the dialog");
  const box = await host.value<{ inModal: boolean; inPanel: boolean; height: number; fits: boolean }>(`(() => {
    const s = document.querySelector(".bs-sheet");
    return { inModal: !!s.closest(".fake-modal-layer"), inPanel: !!s.closest(".qam-panel"), height: s.getBoundingClientRect().height, fits: s.scrollHeight <= s.clientHeight + 1 };
  })()`);
  assert.ok(box.inModal && !box.inPanel && box.height > 120 && box.fits, JSON.stringify(box));
  await page.screenshot({ path: join(SHOTS, "elements-qam-dialog.png") });
  await host.fake(`press("A")`);
  await host.until(() => host.ops("dialog.answer").find((m) => m.p["dialogId"] === "d:3"), "dialog.answer");
  assert.deepEqual(pageErrors, []);
});

const confirm = (): Tree => ({
  type: "elements",
  children: [
    {
      key: "cm",
      tag: "ConfirmModal",
      props: { strTitle: "Delete?", strDescription: "It goes for good", onOK: "h:20", onCancel: "h:21", onEscKeypress: "h:22", bCancelDisabled: true, bDisableBackgroundDismiss: true },
      children: [{ key: "cmb", tag: "p", props: { class: "note" }, children: [{ key: "cmbt", text: "modal body" }] }],
    },
  ],
});

test("modals: Steam's modal manager under a host bar; its buttons are the plugin's; B closes a ConfirmModal whose plugin ignores onCancel", async () => {
  await start();
  await section0();
  await host.push("modal.open", { ...at, pluginName: "Notes", modalId: "m:1", tree: confirm(), rev: 3 });
  await host.until(() => host.value<boolean>(`!!document.querySelector('.fake-modal-dialog ${SCOPE}')?.textContent.includes("modal body")`), "the modal");
  const m = await host.value<Record<string, unknown>>(`(() => {
    const d = document.querySelector(".fake-modal-dialog");
    const bar = d.querySelector(".bathysphere-l3-modal-bar");
    const header = d.querySelector(".DialogHeader");
    return { bar: bar?.textContent, outside: !d.querySelector("[data-bathysphere-l3-mount] .bathysphere-l3-modal-bar"), color: getComputedStyle(d.querySelector('${SCOPE} .note')).color, title: header?.textContent, first: header?.firstElementChild === bar };
  })()`);
  // the bar comes first, before the title Steam draws
  assert.deepEqual(m, { bar: "Notes", outside: true, color: "rgb(10, 20, 30)", title: "NotesDelete?", first: true });
  // Steam gets the host's closing, never the plugin's onEscKeypress, bCancelDisabled or bDisableBackgroundDismiss
  assert.equal(await host.value<string>(`document.querySelector(".fake-modal-dialog .DialogHeader").dataset.props`), "children closeModal onCancel onOK strDescription strTitle");
  await page.screenshot({ path: join(SHOTS, "elements-modal.png") });
  // OK is the plugin's: a press with the modal's rev; the stand-ins close it through hostd, not Steam's closeModal
  assert.equal(await host.fake(`focusLabel("primary:Confirm")`), true);
  await host.fake(`press("A")`);
  assert.deepEqual(await host.until(() => events("h:20")[0], "onOK"), { plugin: PLUGIN, surface: "modal", id: "m:1", handler: "h:20", rev: 3 });
  assert.equal(await host.value<boolean>(`!!document.querySelector(".fake-modal-dialog")`), true, "still open");
  // B closes it at once through hostd; the plugin's onCancel and onEscKeypress are not called
  await host.fake(`press("B")`);
  await host.until(() => host.ops("surface.close").some((x) => x.p["id"] === "m:1"), "surface.close");
  assert.deepEqual(host.ops("surface.close").find((x) => x.p["id"] === "m:1")!.p, { plugin: PLUGIN, surface: "modal", id: "m:1" });
  assert.equal(await host.value<boolean>(`!!document.querySelector(".fake-modal-dialog")`), false);
  assert.equal(events("h:21").length + events("h:22").length, 0);
  // a ModalRoot: a tap outside closes it at once; another closes when hostd says so
  const root = { type: "elements", children: [{ key: "mr", tag: "ModalRoot", props: { onCancel: "h:30", bDisableBackgroundDismiss: true }, children: [{ key: "mrt", text: "root" }] }] };
  await host.push("modal.open", { ...at, pluginName: "Notes", modalId: "m:2", tree: root, rev: 4 });
  await host.until(() => host.value<boolean>(`!!document.querySelector(".fake-modal-position")`), "the second modal");
  assert.equal(await host.value<string>(`document.querySelector(".ModalRoot").dataset.props`), "children closeModal onCancel");
  await page.mouse.click(5, 5);
  await host.until(() => host.ops("surface.close").some((x) => x.p["id"] === "m:2"), "closed by a tap outside");
  assert.equal(await host.value<boolean>(`!!document.querySelector(".fake-modal-position")`), false);
  await host.push("modal.open", { ...at, pluginName: "Notes", modalId: "m:3", tree: { type: "elements", children: [{ key: "x", tag: "div", children: [{ key: "xt", text: "plain" }] }] }, rev: 5 });
  await host.until(() => host.value<boolean>(`document.querySelector(".fake-modal-dialog")?.textContent.includes("plain")`), "a tree without a modal component, in Steam's ModalRoot");
  await host.push("modal.closed", { plugin: PLUGIN, modalId: "m:3" });
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector(".fake-modal-dialog")`)), "modal.closed");
  assert.equal(host.ops("surface.close").filter((x) => x.p["id"] === "m:3").length, 0);
  assert.deepEqual(pageErrors, []);
});

/** EnhancedGV's trees (#46's measurement): set BATHYS_EGV_TREES to a directory holding its delivered.json. */
test("EnhancedGV's captured element trees draw with no page errors", async (t) => {
  const dir = process.env["BATHYS_EGV_TREES"] ?? "";
  if (!dir || !existsSync(join(dir, "delivered.json"))) {
    t.skip("set BATHYS_EGV_TREES to a directory holding EnhancedGV's delivered.json");
    return;
  }
  const egv = "io.github.featherwolf.enhancedgv";
  const got = JSON.parse(readFileSync(join(dir, "delivered.json"), "utf8")) as { received: { ev: string; p: Record<string, unknown> }[] };
  const trees = (surface: string): unknown[] => got.received.filter((m) => m.ev === "surface.tree" && m.p["surface"] === surface).map((m) => m.p["tree"]);
  const [sections, panels] = [trees("gamePageSection"), trees("quickAccessTab")];
  const modals = got.received.filter((m) => m.ev === "modal.open").map((m) => m.p["tree"]);
  assert.ok(sections.length && panels.length && modals.length);
  const sectionTree = sections.reduce((a, b) => (JSON.stringify(b).length > JSON.stringify(a).length ? b : a));
  await start(testPack("webpack"), () => sectionTree);
  host.answers.set("surface.open", (m) => ({ inst: m.p["surface"] === "quickAccessTab" ? 8 : 7, tree: m.p["surface"] === "quickAccessTab" ? panels.at(-1) : sectionTree, rev: 1 }));
  const mounts = { points: [{ plugin: egv, pluginName: "EnhancedGV", point: "gamePage", id: "store", title: "Store" }, { plugin: egv, pluginName: "EnhancedGV", point: "quickAccessTab", id: "main", title: "EnhancedGV" }] };
  await host.push("l3.mounts", mounts);
  const egvAt = { plugin: egv, surface: "gamePageSection", id: "store", inst: 7 };
  await host.until(() => host.lastHealth("elements"), "elements health");
  await host.fake(`navigate("/routes/library/app/570")`);
  await host.until(() => host.value<boolean>(`(document.querySelector('[data-bs-plugin="${egv}"]')?.textContent.length ?? 0) > 200`), "EnhancedGV's section");
  for (const [i, tree] of sections.entries()) await host.push("surface.tree", { ...egvAt, tree, rev: i + 2 });
  await host.push("surface.tree", { ...egvAt, tree: sectionTree, rev: 100 });
  await new Promise((r) => setTimeout(r, 300)); // React draws the newest tree
  await host.until(() => host.ops("ui.layout").some((m) => m.p["plugin"] === egv), "EnhancedGV's refs report their boxes");
  const counts = await host.value<Record<string, number>>(`(() => {
    const p = document.querySelector('[data-bs-plugin="${egv}"]');
    return { buttons: p.querySelectorAll(".DialogButton").length, imgs: p.querySelectorAll("img").length, svgs: p.querySelectorAll("svg").length, styles: p.querySelectorAll("style").length };
  })()`);
  assert.ok(counts["buttons"]! > 10 && counts["imgs"]! > 5 && counts["svgs"]! > 5, JSON.stringify(counts));
  // its CSS (a style element of its tree) styles its rich text in its mount, and nothing of the page's beside it
  const scoped = await host.value<string[]>(`(() => {
    const out = document.createElement("div");
    out.className = "ssp-desc";
    out.append(document.createElement("p"));
    document.body.append(out);
    const r = [getComputedStyle(document.querySelector('[data-bs-plugin="${egv}"] .ssp-desc p')).marginTop, getComputedStyle(out.firstChild).marginTop];
    out.remove();
    return r;
  })()`);
  assert.deepEqual(scoped, ["6px", "16px"]);
  await page.screenshot({ path: join(SHOTS, "egv-section.png"), fullPage: true });
  // a press on a gallery thumbnail round-trips as ui.event with its rev
  const thumb = await host.value<string | null>(`(() => {
    const b = [...document.querySelectorAll('[data-bs-plugin="${egv}"] .DialogButton')].find((x) => x.querySelector("img"));
    return b ? b.getAttribute("data-label") : null;
  })()`);
  assert.ok(thumb);
  await host.fake(`focusLabel(${JSON.stringify(thumb)})`);
  const before = host.msgs.length;
  await host.fake(`press("A")`);
  const press = await host.until(() => host.msgs.slice(before).find((m) => m.op === "ui.event" && m.p["plugin"] === egv), "a press");
  assert.equal(press.p["rev"], 100);
  // its modals (reviews, patch notes) open and B closes them
  for (const [i, tree] of modals.entries()) {
    const id = `m:${100 + i}`;
    await host.push("modal.open", { ...egvAt, pluginName: "EnhancedGV", modalId: id, tree, rev: 200 + i });
    await host.until(() => host.value<boolean>(`!!document.querySelector('.fake-modal-dialog [data-bs-plugin="${egv}"]')`), `modal ${id}`);
    if (i === 0) await page.screenshot({ path: join(SHOTS, "egv-modal.png") });
    await host.fake(`focusLabel("modal-position")`);
    await host.fake(`press("B")`);
    await host.until(() => host.ops("surface.close").some((m) => m.p["id"] === id), `B closes ${id}`);
  }
  // its Quick Access panel
  await host.until(async () => (await host.fake("qam(true)"), host.lastHealth("quickAccessTab")), "qam health");
  await host.fake(`qam(true, ${JSON.stringify(QAM_KEY)})`);
  await host.until(() => host.value<boolean>(`!!document.querySelector(".bathysphere-l3-qam-list")`), "the list");
  await host.fake(`focusLabel(${JSON.stringify(`bathysphere:${QAM_KEY}:${egv}:main`)})`);
  await host.fake(`press("A")`);
  await host.until(() => host.value<boolean>(`(document.querySelector('.qam-panel [data-bs-plugin="${egv}"]')?.textContent.length ?? 0) > 20`), "EnhancedGV's panel");
  await page.screenshot({ path: join(SHOTS, "egv-qam.png") });
  assert.deepEqual(pageErrors, []);
});

/** A gallery whose slide a ref shows full screen (§6.8 rules 10 and 12), and a button after it. */
function gallery(withNode = true): Tree {
  return {
    type: "elements",
    children: [
      ...(withNode
        ? [
            {
              key: "g",
              tag: "div",
              ref: true,
              props: { class: "gallery" },
              children: [
                {
                  key: "gw",
                  tag: "Focusable",
                  props: { "data-label": "slides", onGamepadDirection: "h:13" },
                  children: [
                    { key: "gf", tag: "Focusable", props: { "data-label": "slide", focusable: true, onGamepadDirection: "h:10", onCancelButton: "h:11" }, children: [{ key: "gt", text: "Slide 1" }] },
                    { key: "gn", tag: "Focusable", props: { "data-label": "next", focusable: true }, children: [{ key: "gnt", text: "Slide 2" }] },
                  ],
                },
              ],
            },
          ]
        : []),
      { key: "after", tag: "DialogButton", props: { onClick: "h:12" }, children: [{ key: "at", text: "After" }] },
    ],
  };
}

test("the host layer: a ref's showPopover shows its node over the window, under a host bar; B, hidePopover, the node leaving and the window's blur close it", async () => {
  let withNode = true;
  await start(testPack("webpack"), () => gallery(withNode));
  await host.until(() => host.lastHealth("elements"), "elements health");
  await host.fake(`navigate("/routes/library/app/570")`);
  await host.until(() => host.value<boolean>(`!!document.querySelector('${SCOPE}')?.textContent.includes("Slide 1")`), "the gallery");
  const LAYER = "[data-bathysphere-l3-layer]";
  const state = (): Promise<{ open: boolean; bar: string; inLayer: boolean; inline: boolean; inert: number; mount: boolean }> =>
    host.value(`(() => {
      const l = document.querySelector('${LAYER}');
      const section = [...document.querySelectorAll('${SCOPE}')].find((e) => !l?.contains(e));
      return {
        open: !!l && l.matches(":popover-open"),
        bar: l?.querySelector(".bathysphere-l3-modal-bar")?.textContent ?? "",
        inLayer: !!l?.querySelector('${SCOPE}')?.textContent.includes("Slide 1"),
        inline: !!section?.textContent.includes("Slide 1"),
        inert: document.querySelectorAll("body > [inert]").length,
        mount: !!l?.querySelector("[data-bathysphere-l3-mount] > [data-bs-plugin]"),
      };
    })()`);
  const open = async (op = "showPopover"): Promise<void> => {
    await host.push("ref", { ...at, key: "g", op });
    await host.until(async () => (await state()).open && (await host.fake("focused()")) === "slide", "the layer open, focus in it");
  };
  const layouts = (): unknown[] => host.ops("ui.layout").map((m) => m.p["layer"]);

  await host.fake(`focusLabel("button:After")`);
  await open();
  const s = await state();
  assert.deepEqual([s.bar, s.inLayer, s.inline, s.mount], ["Notes", true, false, true]);
  assert.ok(s.inert > 0, "the rest of the window is inert");
  await host.until(() => layouts().includes("g"), "layout reports the layer");
  // left and right on the focused Focusable go to its onGamepadDirection (not to the container around it); up and
  // down are the layer's, even inside a container that moves between its stops
  assert.equal(await host.fake(`press("LEFT")`), true);
  assert.deepEqual(events("h:10").map((e) => e["value"]), [{ detail: { button: 11 } }]);
  assert.equal(events("h:13").length, 0);
  assert.equal(await host.fake(`press("UP")`), true);
  assert.equal(await host.fake(`press("DOWN")`), true);
  assert.equal(await host.fake("focused()"), "slide");
  assert.equal(events("h:10").length, 1);
  // B is the host's: the layer closes, and the focused Focusable's onCancelButton runs
  assert.equal(await host.fake(`press("B")`), true);
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector('${LAYER}')`)), "closed by B");
  assert.equal(events("h:11").length, 1);
  const closed = await state();
  assert.deepEqual([closed.inline, closed.inert], [true, 0]);
  await host.until(() => layouts().at(-1) === null, "layout reports it closed");
  // Steam's focus is back where it was
  await host.until(async () => (await host.fake("focused()")) === "button:After", "focus back");

  // hidePopover closes it, without the onCancelButton
  await open();
  await host.push("ref", { ...at, key: "g", op: "hidePopover" });
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector('${LAYER}')`)), "closed by hidePopover");
  assert.equal(events("h:11").length, 1);

  // a host dialog of the plugin: the layer closes first (its onCancelButton runs), and none opens over the dialog
  await open();
  await host.push("dialog.open", { dialogId: "d:9", plugin: PLUGIN, pluginName: "Notes", kind: "confirm", title: "Open?", body: "example.com", ok: "Open", cancel: "Close" });
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector('${LAYER}')`)), "closed by the host dialog");
  assert.equal(events("h:11").length, 2);
  await host.push("ref", { ...at, key: "g", op: "showPopover" });
  await new Promise((r) => setTimeout(r, 200));
  assert.equal(await host.value<boolean>(`!!document.querySelector('${LAYER}')`), false, "no layer over the dialog");
  await host.push("dialog.closed", { dialogId: "d:9", plugin: PLUGIN });
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector(".bs-dialog")`)), "the dialog gone", 3000).catch(() => undefined);

  // exitFullscreen closes it, without the onCancelButton
  await open("requestFullscreen");
  await host.push("ref", { ...at, key: "g", op: "exitFullscreen" });
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector('${LAYER}')`)), "closed by exitFullscreen");
  assert.equal(events("h:11").length, 2);

  // the window losing focus (Steam's Quick Access or Steam menu): the host closes it
  await open();
  await host.value(`window.dispatchEvent(new Event("blur")), true`);
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector('${LAYER}')`)), "closed by the blur");
  assert.equal(events("h:11").length, 3);
  assert.equal((await state()).inert, 0);

  // a new element at the top of the page (a modal of Steam's)
  await open();
  await host.value(`document.body.appendChild(document.createElement("div")).className = "a-modal", true`);
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector('${LAYER}')`)), "closed by a modal");
  assert.equal((await state()).inert, 0);

  // the node leaving the tree
  await open();
  withNode = false;
  await host.push("surface.tree", { ...at, rev: 99, tree: gallery(false) });
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector('${LAYER}')`)), "closed as its node left");
  assert.equal((await state()).inert, 0);
  assert.deepEqual(pageErrors, []);
});

test("the host layer goes with its view: a slot Steam stops drawing closes it, and drawing it again shows no layer without a new call", async () => {
  const tree = (selected: number): Tree => ({
    type: "elements",
    children: [
      {
        key: "dd",
        tag: "DropdownItem",
        props: { label: "Order", rgOptions: [{ data: 0 }, { data: 1, label: "Other" }], selectedOption: selected, onChange: "h:3" },
        children: [{ key: "dd.l", slot: "rgOptions/0/label", children: [{ key: "L", tag: "div", ref: true, children: [{ key: "Lt", text: "Picture" }] }] }],
      },
      { key: "after", tag: "DialogButton", props: { onClick: "h:12" }, children: [{ key: "at", text: "After" }] },
    ],
  });
  await start(testPack("webpack"), () => tree(0));
  await host.until(() => host.lastHealth("elements"), "elements health");
  await host.fake(`navigate("/routes/library/app/570")`);
  await host.until(() => host.value<boolean>(`!!document.querySelector('${SCOPE}')?.textContent.includes("Picture")`), "the slot drawn");
  const LAYER = "[data-bathysphere-l3-layer]";
  await host.push("ref", { ...at, key: "L", op: "showPopover" });
  await host.until(() => host.value<boolean>(`!!document.querySelector('${LAYER}')?.matches(":popover-open")`), "the layer open");
  await host.push("surface.tree", { ...at, rev: 50, tree: tree(1) });
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector('${LAYER}')`)), "closed with its view");
  assert.equal(await host.value<number>(`document.querySelectorAll("body > [inert]").length`), 0);
  await host.push("surface.tree", { ...at, rev: 51, tree: tree(0) });
  await host.until(() => host.value<boolean>(`!!document.querySelector('${SCOPE}')?.textContent.includes("Picture")`), "the slot drawn again");
  await new Promise((r) => setTimeout(r, 200));
  assert.equal(await host.value<boolean>(`!!document.querySelector('${LAYER}')`), false);
  assert.deepEqual(pageErrors, []);
});

/** A context menu (§5.6 `showContextMenu`): a Menu with a group and two items. */
const menu = (): Tree => ({
  type: "elements",
  children: [
    {
      key: "mn",
      tag: "Menu",
      props: { label: "Sort by", cancelText: "Back", onCancel: "h:40" },
      children: [
        { key: "mi1", tag: "MenuItem", props: { onSelected: "h:41" }, children: [{ key: "mi1t", text: "Name" }] },
        { key: "mg", tag: "MenuGroup", props: { label: "More" }, children: [{ key: "mi2", tag: "MenuItem", props: { onSelected: "h:42" }, children: [{ key: "mi2t", text: "Date" }] }] },
      ],
    },
  ],
});

test("a Menu modal: Steam's context menu, the host bar first; an item's press is the plugin's onSelected and hides it, B closes it through hostd", async () => {
  await start();
  await section0();
  await host.push("modal.open", { ...at, pluginName: "Notes", modalId: "m:5", tree: menu(), rev: 6 });
  await host.until(() => host.value<boolean>(`!!document.querySelector('.fake-context-menu-layer ${SCOPE}')?.textContent.includes("Date")`), "the context menu");
  const m = await host.value<Record<string, unknown>>(`(() => {
    const menu = document.querySelector(".fakeContextMenu");
    const bar = menu.querySelector(".bathysphere-l3-modal-bar");
    const labels = [...menu.querySelectorAll(".bathysphere-l3-menu-label")].map((e) => e.textContent);
    const first = menu.querySelector(".bathysphere-l3-modal-bar, .bathysphere-l3-menu-label, .contextMenuItem, .fakeMenuLabel");
    return { first: first?.className, steamLabel: !!menu.querySelector(".fakeMenuLabel"), labels, cancel: menu.querySelector(".fakeMenuCancel")?.textContent, bar: bar?.textContent, outside: !menu.querySelector("[data-bathysphere-l3-mount] .bathysphere-l3-modal-bar"), items: [...menu.querySelectorAll(".contextMenuItem")].map((e) => e.textContent), modal: !!document.querySelector(".fake-modal-dialog") };
  })()`);
  // the host bar first, then the plugin's label (not Steam's, which comes before the items), its items, which are Steam's
  // menu items (the group's label is text), and Steam's cancel text
  assert.deepEqual(m, { first: "bathysphere-l3-modal-bar", steamLabel: false, labels: ["Sort by", "More"], cancel: "Back", bar: "Notes", outside: true, items: ["Name", "Date"], modal: false });
  await page.screenshot({ path: join(SHOTS, "elements-menu.png") });
  // A on an item: the plugin's onSelected with the tree's rev; Steam hides the menu, and the host sends no close (the stand-ins close it)
  assert.equal(await host.fake(`focusLabel("menu:Date")`), true);
  await host.fake(`press("A")`);
  assert.deepEqual(await host.until(() => events("h:42")[0], "onSelected"), { plugin: PLUGIN, surface: "modal", id: "m:5", handler: "h:42", rev: 6 });
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector(".fakeContextMenu")`)), "hidden");
  await new Promise((r) => setTimeout(r, 100));
  assert.equal(host.ops("surface.close").filter((x) => x.p["id"] === "m:5").length, 0);
  // the stand-ins do not close it: the host does, a second later
  await host.until(() => host.ops("surface.close").some((x) => x.p["id"] === "m:5"), "the host's close");
  await host.push("modal.closed", { plugin: PLUGIN, modalId: "m:5" });
  await host.push("modal.open", { ...at, pluginName: "Notes", modalId: "m:6", tree: menu(), rev: 7 });
  await host.until(() => host.value<boolean>(`!!document.querySelector(".fakeContextMenu")`), "the menu again");
  // B closes it at once through hostd (its surface.closed runs the Menu's onCancel in the stand-ins)
  assert.equal(await host.fake(`focusLabel("menu:Name")`), true);
  await host.fake(`press("B")`);
  await host.until(() => host.ops("surface.close").some((x) => x.p["id"] === "m:6"), "surface.close");
  await host.until(async () => !(await host.value<boolean>(`!!document.querySelector(".fakeContextMenu")`)), "hidden by B");
  assert.equal(events("h:40").length + events("h:41").length, 0);
  assert.deepEqual(pageErrors, []);
});

test("a MenuItem outside Steam's context menu is Steam's DialogButton; with a host dialog open a Menu modal is Steam's modal, and the dialog a sheet on top of it", async () => {
  await start(testPack("webpack"), () => {
    const s = section();
    s.children.push({ key: "stray", tag: "MenuItem", props: { onSelected: "h:50" }, children: [{ key: "strayt", text: "Stray item" }] });
    return s;
  });
  await section0();
  // Steam's MenuItem needs its menu (it throws without one): here it is a button that sends its onSelected
  assert.equal(await host.value<boolean>(`!!document.querySelector('${SCOPE}')?.textContent.includes("Stray item")`), true);
  const label = await host.value<string>(`[...document.querySelectorAll('${SCOPE} [data-label^="button:"]')].find((e) => e.textContent === "Stray item")?.dataset.label`);
  assert.equal(await host.fake(`focusLabel(${JSON.stringify(label)})`), true);
  await host.fake(`press("A")`);
  await host.until(() => events("h:50")[0], "onSelected");
  await host.push("dialog.open", { dialogId: "d:2", plugin: PLUGIN, pluginName: "Notes", kind: "confirm", title: "Open?", body: "example.com", ok: "Open", cancel: "Close" });
  await host.until(() => host.value<boolean>(`!!document.querySelector(".bs-layer")?.textContent.includes("Open?")`), "the dialog");
  await host.push("modal.open", { ...at, pluginName: "Notes", modalId: "m:8", tree: menu(), rev: 9 });
  await host.until(() => host.value<boolean>(`!!document.querySelector(".bathysphere-l3-sheet")?.textContent.includes("Open?")`), "the dialog in a sheet");
  assert.equal(await host.value<boolean>(`!!document.querySelector(".fakeContextMenu")`), false);
  assert.equal(await host.value<boolean>(`[...document.querySelectorAll(".fake-modal-layer")].some((l) => !l.querySelector(".bathysphere-l3-sheet") && l.textContent.includes("Date"))`), true);
  assert.equal(await host.value<boolean>(`[...document.querySelectorAll(".fake-modal-layer")].at(-1).contains(document.querySelector(".bs-layer"))`), true);
  assert.equal(await host.value<number>(`document.querySelectorAll(".bs-layer").length`), 1);
  assert.equal(await host.fake("focused()"), "bathysphere-l3-sheet");
  assert.deepEqual(pageErrors, []);
});
