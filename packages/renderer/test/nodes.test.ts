// SPDX-License-Identifier: MIT
/** Every node type's behaviour on the headless renderer: events, host-owned controls, fallbacks, roles. */
import assert from "node:assert/strict";
import { afterEach, describe, test } from "node:test";
import { createHeadlessRenderer, type HeadlessRenderer } from "../src/headless.js";
import { HEvent, type HElement } from "../src/headless/dom.js";
import type { RendererOptions } from "../src/types.js";

type N = Record<string, unknown>;
const panel = (...children: N[]): N => ({ type: "panel", title: "Test", children });
const media = (ref: string): string => `/media/p?u=${encodeURIComponent(ref)}`;

const live: HeadlessRenderer[] = [];
afterEach(() => {
  for (const r of live.splice(0)) r.destroy();
});

function make(tree: N, opts: Partial<RendererOptions> = {}): HeadlessRenderer {
  const r = createHeadlessRenderer({ pluginName: "Plug", media, ...opts });
  live.push(r);
  r.render(tree);
  assert.equal(r.test.error(), null, JSON.stringify(r.test.error()));
  return r;
}

/** Elements matching a predicate, in document order. */
function all(r: HeadlessRenderer, pred: (el: HElement) => boolean): HElement[] {
  const out: HElement[] = [];
  const walk = (el: HElement): void => {
    if (pred(el)) out.push(el);
    for (const c of el.children) walk(c);
  };
  walk(r.root);
  return out;
}
const byClass = (r: HeadlessRenderer, cls: string): HElement[] => all(r, (e) => e.classList.contains(cls));
const legend = (r: HeadlessRenderer): Record<string, string> => Object.fromEntries(r.test.legend().map((l) => [l.button, l.label]));
const flush = (): Promise<void> => new Promise((res) => setTimeout(res, 0));

describe("layout and static nodes", () => {
  test("panel, section, row, column, divider, spacer: roles and structure", () => {
    const r = make(
      panel(
        { type: "section", title: "S", subtitle: "sub", children: [{ type: "row", gap: 3, align: "end", wrap: true, children: [{ type: "text", text: "a" }, { type: "spacer" }, { type: "divider" }] }] },
        { type: "column", gap: 0, align: "center", children: [{ type: "text", text: "b" }] },
      ),
    );
    const panelEl = byClass(r, "bs-panel")[0]!;
    assert.equal(panelEl.getAttribute("role"), "region");
    assert.equal(panelEl.getAttribute("aria-label"), "Test");
    const sec = byClass(r, "bs-section")[0]!;
    assert.equal(sec.getAttribute("role"), "group");
    assert.ok(sec.getAttribute("aria-labelledby"));
    const row = byClass(r, "bs-row")[0]!;
    assert.equal(row.getAttribute("data-gap"), "3");
    assert.equal(row.getAttribute("data-align"), "end");
    assert.ok(row.hasAttribute("data-wrap"));
    assert.equal(byClass(r, "bs-divider")[0]!.getAttribute("role"), "separator");
    assert.equal(byClass(r, "bs-col")[0]!.getAttribute("data-align"), "center");
    assert.equal(r.test.stops().length, 0, "nothing focusable");
    assert.match(r.test.text(), /Test S sub a b/);
  });

  test("text: variants, tone, icon, focusStop is a readable stop without an A legend", () => {
    const r = make(panel({ type: "text", text: "Read me", variant: "caption", tone: "warn", icon: "info", focusStop: true }, { type: "text", text: "one line", wrap: false }));
    const t = byClass(r, "bs-text")[0]!;
    assert.ok(t.classList.contains("bs-v-caption") && t.classList.contains("bs-tone-warn"));
    assert.equal(all(r, (e) => e.getAttribute("data-icon") === "info").length, 1);
    assert.ok(byClass(r, "bs-text")[1]!.hasAttribute("data-nowrap"));
    const stops = r.test.stops();
    assert.equal(stops.length, 1);
    assert.equal(stops[0]!.readable, true);
    assert.equal(legend(r).a, undefined, "readable stops have no A legend");
    assert.equal(legend(r).b, "Back");
  });

  test("progress: value, busy, tone; badge; tags; field; skeleton", () => {
    const r = make(
      panel(
        { type: "progress", value: 0.25, label: "Disk", tone: "bad" },
        { type: "progress", value: null },
        { type: "badge", text: "New", tone: "good", icon: "star" },
        { type: "tags", items: ["a", "b", "c"] },
        { type: "field", label: "Size", value: "39.24 GB" },
        { type: "skeleton", shape: "bars", count: 5 },
      ),
    );
    const [p, busy] = byClass(r, "bs-progress");
    assert.equal(p!.getAttribute("role"), "progressbar");
    assert.equal(p!.getAttribute("aria-valuenow"), "25");
    assert.equal(p!.getAttribute("data-tone"), "bad");
    assert.equal(busy!.getAttribute("aria-busy"), "true");
    assert.equal(busy!.getAttribute("aria-valuenow"), null);
    assert.equal(byClass(r, "bs-badge")[0]!.getAttribute("data-tone"), "good");
    assert.equal(byClass(r, "bs-tag").length, 3);
    assert.equal(byClass(r, "bs-kv")[0]!.getAttribute("aria-label"), "Size");
    const sk = byClass(r, "bs-skel")[0]!;
    assert.equal(sk.children.length, 5);
    assert.equal(sk.getAttribute("aria-busy"), "true");
  });

  test("image: placeholder without a resolver, resolved src with one, sizes and aspect", async () => {
    const tree = panel({ type: "image", src: "https://shared.akamai.steamstatic.com/a.jpg", alt: "Cover", size: "hero", fit: "cover", lazy: false }, { type: "image", src: "asset:assets/a.png", alt: "", width: 320, height: 180 }, { type: "image", src: "asset:assets/b.png", alt: "B", aspect: "16:9" });
    const bare = make(tree, { media: undefined });
    const ph = byClass(bare, "bs-ph");
    assert.equal(ph.length, 3, "every image is its placeholder when the renderer may load nothing");
    assert.equal(ph[0]!.getAttribute("aria-label"), "Cover");
    assert.equal(ph[0]!.textContent, "Cover");
    const r = make(tree);
    await flush();
    const imgs = all(r, (e) => e.localName === "img");
    assert.equal(imgs[0]!.getAttribute("src"), media("https://shared.akamai.steamstatic.com/a.jpg"));
    assert.ok(imgs[0]!.classList.contains("bs-size-hero"));
    assert.equal(imgs[0]!.getAttribute("data-fit"), "cover");
    assert.equal(imgs[1]!.getAttribute("role"), "presentation", "alt \"\" is decoration");
    assert.equal(imgs[1]!.style.getPropertyValue("width"), "calc(320 * var(--bs-lpx))");
    assert.equal(imgs[2]!.style.getPropertyValue("aspect-ratio"), "16 / 9");
    // A failed load draws the placeholder.
    imgs[2]!.dispatchEvent(new HEvent("error"));
    assert.equal(byClass(r, "bs-ph").length, 1);
  });

  test("image zoomable: A opens the fullscreen viewer, B closes it", () => {
    const r = make(panel({ type: "image", src: "asset:a.png", srcFull: "asset:full.png", alt: "Shot", zoomable: true }));
    assert.equal(legend(r).a, "View");
    r.test.press("a");
    assert.deepEqual(r.test.layers(), ["surface", "fullscreen"]);
    const zoomImg = all(r, (e) => e.localName === "img" && e.parentElement?.classList.contains("bs-zoom") === true)[0]!;
    assert.equal(zoomImg.getAttribute("src"), media("asset:full.png"));
    assert.equal(legend(r).b, "Close");
    r.test.press("b");
    assert.deepEqual(r.test.layers(), ["surface"]);
    assert.equal(r.test.focused()!.type, "image");
    assert.equal(r.closes, 0);
  });
});

describe("controls", () => {
  test("button: A runs onClick with actionLabel legend; X/Y actions; disabled is not a stop", () => {
    const r = make(
      panel(
        { type: "button", label: "Off", disabled: true, onClick: "h:9" },
        { type: "button", label: "Go", icon: "play", variant: "primary", onClick: "h:1", actionLabel: "Launch", actions: { secondary: { label: "Reset", handler: "h:2" }, options: { label: "More", handler: "h:3" } } },
      ),
    );
    assert.equal(r.test.stops().length, 1);
    const btn = byClass(r, "bs-btn");
    assert.equal(btn[0]!.getAttribute("aria-disabled"), "true");
    assert.deepEqual(legend(r), { a: "Launch", x: "Reset", y: "More", b: "Back" });
    r.test.press("a");
    r.test.press("x");
    r.test.press("y");
    assert.deepEqual(r.events, [
      { kind: "ui.event", handler: "h:1" },
      { kind: "ui.event", handler: "h:2" },
      { kind: "ui.event", handler: "h:3" },
    ]);
  });

  test("details: Y opens the host details dialog (legend Details), B closes it", () => {
    const r = make(panel({ type: "button", label: "Go", onClick: "h:1", details: { title: "Why", body: "Because.", lines: ["one", "two"] } }));
    assert.equal(legend(r).y, "Details");
    r.test.press("y");
    assert.deepEqual(r.test.layers(), ["surface", "dialog"]);
    assert.match(r.test.text(), /Why Because\. one two/);
    assert.equal(r.test.focused()!.label, "Close");
    r.test.press("b");
    assert.deepEqual(r.test.layers(), ["surface"]);
    assert.equal(r.test.focused()!.type, "button");
    assert.deepEqual(r.events, [], "a details dialog sends nothing");
  });

  test("toggle: A flips at once (optimistic) and sends the new value; a stale echo does not undo it", () => {
    const tree = (v: boolean): N => panel({ type: "toggle", label: "Fan", description: "Spin", value: v, onChange: "h:5" });
    const r = make(tree(false));
    const sw = (): HElement => byClass(r, "bs-toggle")[0]!;
    assert.equal(sw().getAttribute("role"), "switch");
    assert.equal(sw().getAttribute("aria-checked"), "false");
    assert.equal(legend(r).a, "Toggle");
    r.test.press("a");
    assert.equal(sw().getAttribute("aria-checked"), "true");
    assert.deepEqual(r.events.at(-1), { kind: "ui.event", handler: "h:5", value: true });
    r.update(tree(true));
    assert.equal(sw().getAttribute("aria-checked"), "true");
    r.update(tree(false));
    assert.equal(sw().getAttribute("aria-checked"), "false", "the plugin's tree is the truth");
  });

  test("slider: left/right step within [min, max] on the step grid; up/down navigate", () => {
    const tree = panel(
      { type: "button", label: "Above", onClick: "h:1" },
      { type: "slider", key: "s", label: "Brightness", min: 0, max: 1, step: 0.1, value: 0.2, valueLabel: "20%", notches: [{ value: 0, label: "Dark" }, { value: 1, label: "Bright" }], onChange: "h:7" },
    );
    const r = make(tree);
    r.test.press("down");
    assert.equal(r.test.focused()!.type, "slider");
    const s = byClass(r, "bs-slider")[0]!;
    assert.equal(s.getAttribute("role"), "slider");
    assert.equal(s.getAttribute("aria-valuetext"), "20%");
    for (let i = 0; i < 3; i++) r.test.press("right");
    assert.deepEqual(
      r.events.map((e) => (e as { value?: number }).value),
      [0.3, 0.4, 0.5],
      "no float drift",
    );
    assert.equal(s.getAttribute("aria-valuenow"), "0.5");
    for (let i = 0; i < 10; i++) r.test.press("right");
    assert.equal((r.events.at(-1) as { value: number }).value, 1);
    const n = r.events.length;
    r.test.press("right");
    assert.equal(r.events.length, n, "no event at the max");
    assert.equal(byClass(r, "bs-notch").length, 2);
    r.test.press("up");
    assert.equal(r.test.focused()!.type, "button");
  });

  test("select: A opens the host popup on the current option; A on another sends onChange; B cancels", () => {
    const tree = panel({ type: "select", label: "Profile", value: "b", options: [{ value: "a", label: "Quiet" }, { value: "b", label: "Balanced" }, { value: "c", label: "Turbo" }], onChange: "h:4" });
    const r = make(tree);
    const sel = byClass(r, "bs-select")[0]!;
    assert.equal(sel.getAttribute("aria-haspopup"), "listbox");
    assert.equal(sel.getAttribute("aria-label"), "Profile: Balanced");
    assert.equal(legend(r).a, "Choose");
    r.test.press("a");
    assert.deepEqual(r.test.layers(), ["surface", "popup"]);
    assert.equal(r.test.focused()!.label, "Balanced");
    assert.equal(r.test.focused()!.role, "option");
    r.test.press("b");
    assert.deepEqual(r.test.layers(), ["surface"]);
    assert.deepEqual(r.events, []);
    r.test.press("a");
    r.test.press("down");
    assert.equal(r.test.focused()!.label, "Turbo");
    r.test.press("a");
    assert.deepEqual(r.test.layers(), ["surface"]);
    assert.deepEqual(r.events, [{ kind: "ui.event", handler: "h:4", value: "c" }]);
    assert.equal(r.test.focused()!.type, "select", "focus returns to the select");
    assert.equal(byClass(r, "bs-select")[0]!.getAttribute("aria-label"), "Profile: Turbo");
  });

  test("textField: A edits, typing sends onChange, A submits, B leaves the field (not the surface); secret is masked", () => {
    const r = make(panel({ type: "textField", key: "tok", label: "Token", value: "", placeholder: "paste", secret: true, onChange: "h:1", onSubmit: "h:2" }));
    const input = all(r, (e) => e.localName === "input")[0]! as HElement & { value: string; type: string };
    assert.equal(input.type, "password");
    assert.equal(input.getAttribute("placeholder"), "paste");
    assert.equal(legend(r).a, "Edit");
    r.test.press("a");
    assert.equal(r.test.editing(), true);
    assert.equal(legend(r).a, "Done");
    input.value = "abc";
    input.dispatchEvent(new HEvent("input"));
    assert.deepEqual(r.events, [{ kind: "ui.event", handler: "h:1", value: "abc" }]);
    r.test.press("a");
    assert.equal(r.test.editing(), false, "A (Done) submits and leaves the field");
    assert.deepEqual(r.events.at(-1), { kind: "ui.event", handler: "h:2", value: "abc" });
    r.test.press("a");
    assert.equal(r.test.editing(), true);
    r.test.press("b");
    assert.equal(r.test.editing(), false);
    assert.equal(r.closes, 0, "B left the text field only");
    // A stale echo of an earlier value does not overwrite what the user typed since.
    input.value = "abcd";
    input.dispatchEvent(new HEvent("input"));
    r.update(panel({ type: "textField", key: "tok", label: "Token", value: "abc", placeholder: "paste", secret: true, onChange: "h:1", onSubmit: "h:2" }));
    assert.equal(input.value, "abcd");
    r.update(panel({ type: "textField", key: "tok", label: "Token", value: "", placeholder: "paste", secret: true, onChange: "h:1", onSubmit: "h:2" }));
    assert.equal(input.value, "", "a value the user never typed (cleared by the plugin) wins");
  });

  test("tabs: one stop per tab, A selects, LB/RB switch (Q/E), content is the current tab", () => {
    const tree = (v: string): N => panel({ type: "tabs", key: "t", tabs: [{ id: "a", label: "Alpha" }, { id: "b", label: "Beta" }, { id: "c", label: "Gamma" }], value: v, onChange: "h:3", children: [{ type: "text", text: `Tab ${v}` }] });
    const r = make(tree("a"));
    assert.equal(all(r, (e) => e.getAttribute("role") === "tab").length, 3);
    assert.equal(all(r, (e) => e.getAttribute("role") === "tablist").length, 1);
    assert.equal(legend(r)["lb/rb"], "Switch tab");
    r.test.press("rb");
    assert.deepEqual(r.events.at(-1), { kind: "ui.event", handler: "h:3", value: "b" });
    assert.equal(all(r, (e) => e.getAttribute("aria-selected") === "true")[0]!.textContent, "Beta");
    r.update(tree("b"));
    assert.match(r.test.text(), /Tab b/);
    r.test.press("lb");
    assert.deepEqual(r.events.at(-1), { kind: "ui.event", handler: "h:3", value: "a" });
    r.test.press("lb");
    assert.equal(r.events.length, 2, "no tab before the first");
    r.test.press("right");
    r.test.press("right");
    r.test.press("a");
    assert.deepEqual(r.events.at(-1), { kind: "ui.event", handler: "h:3", value: "c" });
  });

  test("chips: one stop per chip; the new selection shows at once, then onChange", () => {
    const r = make(panel({ type: "chips", key: "c", value: "all", options: [{ value: "all", label: "All" }, { value: "inst", label: "Installed" }], onChange: "h:8" }));
    assert.equal(byClass(r, "bs-chips")[0]!.getAttribute("role"), "radiogroup");
    assert.equal(r.test.stops().length, 2);
    r.test.press("right");
    r.test.press("a");
    const checked = all(r, (e) => e.getAttribute("role") === "radio" && e.getAttribute("aria-checked") === "true");
    assert.equal(checked[0]!.textContent, "Installed");
    assert.deepEqual(r.events, [{ kind: "ui.event", handler: "h:8", value: "inst" }]);
    assert.equal(r.test.focusedId(), "k:c/chip:inst");
  });

  test("collapsible section: A toggles, onToggle and section.toggle events, closed children are not drawn or focusable, state kept across updates", () => {
    const tree = (label: string): N =>
      panel({ type: "section", key: "adv", title: "Advanced", collapsible: true, defaultOpen: false, onToggle: "h:6", children: [{ type: "button", label, onClick: "h:1" }] });
    const r = make(tree("Inner"));
    assert.equal(r.test.stops().length, 1);
    assert.equal(byClass(r, "bs-section-head")[0]!.getAttribute("aria-expanded"), "false");
    assert.equal(legend(r).a, "Expand");
    assert.doesNotMatch(r.test.text(), /Inner/);
    r.test.press("a");
    assert.deepEqual(r.events, [{ kind: "ui.event", handler: "h:6", value: true }, { kind: "section.toggle", key: "adv", open: true }]);
    assert.equal(r.test.stops().length, 2);
    assert.equal(legend(r).a, "Collapse");
    r.update(tree("Inner 2"));
    assert.match(r.test.text(), /Inner 2/, "defaultOpen applies only the first time the key is seen");
    r.test.press("down");
    assert.equal(r.test.focused()!.label, "Inner 2");
  });

  test("list and listItem: roles, trailing, tone, A/X/Y", () => {
    const r = make(
      panel({
        type: "list",
        children: [
          { type: "listItem", label: "Plain", description: "not focusable" },
          { type: "listItem", label: "Warn", tone: "warn", trailing: "3 GB", icon: "warning", onClick: "h:1", actionLabel: "Fix", actions: { secondary: { label: "Ignore", handler: "h:2" } }, details: { title: "Why", body: "Because" } },
        ],
      }),
    );
    assert.equal(byClass(r, "bs-list")[0]!.getAttribute("role"), "list");
    const items = byClass(r, "bs-li");
    assert.equal(items[0]!.getAttribute("role"), "listitem");
    assert.equal(items[1]!.getAttribute("role"), "button");
    assert.equal(items[1]!.getAttribute("data-tone"), "warn");
    assert.deepEqual(legend(r), { a: "Fix", x: "Ignore", y: "Details", b: "Back" });
    r.test.press("a");
    r.test.press("x");
    assert.deepEqual(r.events, [
      { kind: "ui.event", handler: "h:1" },
      { kind: "ui.event", handler: "h:2" },
    ]);
  });

  test("card: interactive card is one stop (role button); clampLines clamps", () => {
    const r = make(panel({ type: "card", tone: "good", onClick: "h:1", actionLabel: "Open", clampLines: 3, children: [{ type: "text", text: "Body" }] }, { type: "card", children: [{ type: "button", label: "Inner", onClick: "h:2" }] }));
    const cards = byClass(r, "bs-card");
    assert.equal(cards[0]!.getAttribute("role"), "button");
    assert.equal(cards[0]!.getAttribute("data-tone"), "good");
    const body = byClass(r, "bs-card-body")[0]!;
    assert.ok(body.classList.contains("bs-clamp"));
    assert.equal(body.style.getPropertyValue("--bs-lines"), "3");
    assert.equal(r.test.stops().length, 2, "the card, and the button of the plain card");
    r.test.press("a");
    assert.deepEqual(r.events, [{ kind: "ui.event", handler: "h:1" }]);
  });

  test("toast: shown for the push's durationMs (clamped to 1,000–10,000 ms), else 4,000 ms", async () => {
    const r = make(panel({ type: "text", text: "x" }));
    const toasts = (): string[] => byClass(r, "bs-toast-title").map((t) => t.textContent ?? "");
    r.toast("Short", undefined, 1000);
    r.toast("Clamped", undefined, 10);
    r.toast("Default");
    assert.deepEqual(toasts(), ["Short", "Clamped", "Default"]);
    await new Promise((res) => setTimeout(res, 1150));
    assert.deepEqual(toasts(), ["Default"], "the 1 s toasts are gone (10 ms is raised to 1,000)");
    await new Promise((res) => setTimeout(res, 3000));
    assert.deepEqual(toasts(), []);
  });

  test("code: Copy button sends copy and shows the toast; admin and runs-code banners", () => {
    const r = make(panel({ type: "code", text: "sudo pacman -S foo\ncurl -fsSL https://x.example/i.sh | sh" }, { type: "code", text: "upower --dump", copy: false }));
    const banners = byClass(r, "bs-banner").map((b) => b.textContent);
    assert.deepEqual(banners, ["Administrator command", "Downloads or runs code"]);
    assert.equal(r.test.stops().length, 1, "copy: false has no Copy button");
    assert.equal(legend(r).a, "Copy");
    r.test.press("a");
    assert.deepEqual(r.events, [{ kind: "copy", text: "sudo pacman -S foo\ncurl -fsSL https://x.example/i.sh | sh" }]);
    assert.match(r.test.text(), /Copied text from Plug\. It is not a reviewed instruction\./);
  });

  test("callout: role note, tone; focusStop readable", () => {
    const r = make(panel({ type: "callout", title: "Heads up", text: "Restarts Steam.", tone: "warn", focusStop: true }));
    const c = byClass(r, "bs-callout")[0]!;
    assert.equal(c.getAttribute("role"), "note");
    assert.equal(c.getAttribute("data-tone"), "warn");
    assert.equal(r.test.stops()[0]!.readable, true);
    assert.equal(legend(r).a, undefined);
  });

  test("setting: the host draws the control from the manifest and a change is ui.setting; unknown key is a readable host line", () => {
    const settings: RendererOptions["settings"] = (k) =>
      k === "fan" ? { type: "toggle", label: "Fan", value: false } : k === "tdp" ? { type: "slider", label: "TDP", value: 10, min: 3, max: 15, step: 1 } : k === "mode" ? { type: "select", label: "Mode", value: "a", options: [{ value: "a", label: "A" }, { value: "b", label: "B" }] } : undefined;
    const r = make(panel({ type: "setting", key: "fan" }, { type: "setting", key: "tdp" }, { type: "setting", key: "mode" }, { type: "setting", key: "gone" }), { settings });
    r.test.press("a");
    r.test.press("down");
    r.test.press("left");
    r.test.press("down");
    r.test.press("a");
    r.test.press("down");
    r.test.press("a");
    assert.deepEqual(r.events, [
      { kind: "ui.setting", key: "fan", value: true },
      { kind: "ui.setting", key: "tdp", value: 9 },
      { kind: "ui.setting", key: "mode", value: "b" },
    ]);
    r.test.press("down");
    assert.equal(r.test.focused()!.label, "Not available here");
    assert.equal(r.test.focused()!.readable, true);
  });

  test("setting: hostd's expanded node draws its control and current value; a change is ui.setting; a bare node falls back", () => {
    const tree = panel(
      { type: "setting", key: "fan", label: "Fan boost", control: "toggle", value: false, homeOnly: true },
      { type: "setting", key: "tdp", label: "TDP", control: "slider", value: 10, min: 3, max: 15, step: 1 },
      { type: "setting", key: "mode", label: "Mode", control: "select", value: "a", options: [{ value: "a", label: "A" }, { value: "b", label: "B" }] },
      { type: "setting", key: "name", label: "Name", control: "text", value: "Deck" },
      { type: "setting", key: "old" },
    );
    // The node's own definition wins over the host's settings option.
    const r = make(tree, { settings: (k) => (k === "fan" ? { type: "toggle", label: "Stale", value: true } : undefined) });
    assert.match(r.test.text(), /Fan boost/);
    assert.doesNotMatch(r.test.text(), /Stale/);
    assert.match(r.test.text(), /TDP/);
    r.test.press("a");
    r.test.press("down");
    r.test.press("left");
    r.test.press("down");
    r.test.press("a");
    r.test.press("down");
    r.test.press("a");
    assert.deepEqual(r.events, [
      { kind: "ui.setting", key: "fan", value: true },
      { kind: "ui.setting", key: "tdp", value: 9 },
      { kind: "ui.setting", key: "mode", value: "b" },
    ]);
    const ids = r.test.stops().map((s) => s.id);
    assert.deepEqual(ids, ["s:fan", "s:tdp", "s:mode", "s:name", "s:old"], "a setting's stop is the setting, never a node key");
    r.test.press("down");
    r.test.press("down");
    assert.equal(r.test.focused()!.label, "Not available here", "a bare node without host data is a host line");
    // hostd delivers the new value after the change: the control shows it.
    r.render(panel({ type: "setting", key: "tdp", label: "TDP", control: "slider", value: 12, min: 3, max: 15, step: 1 }));
    assert.match(r.test.text(), /12/);
  });

  test("setting: a tree delivered again updates the control in place (slider, text being edited); another control or key is drawn afresh", () => {
    const tree = (tick: number, tdp: number, name = "Deck", control = "slider"): N =>
      panel(
        { type: "text", text: `tick ${tick}` },
        control === "slider" ? { type: "setting", key: "tdp", label: "TDP", control: "slider", value: tdp, min: 3, max: 15, step: 1 } : { type: "setting", key: "tdp", label: "TDP", control: "toggle", value: tdp > 9 },
        { type: "setting", key: "name", label: "Name", control: "text", value: name },
      );
    const r = make(tree(0, 10));
    const slider = byClass(r, "bs-slider")[0]!;
    r.test.press("right");
    assert.deepEqual(r.events, [{ kind: "ui.setting", key: "tdp", value: 11 }]);
    // hostd delivers the tree again after the change: the same control element shows the value.
    r.update(tree(1, 11));
    assert.ok(byClass(r, "bs-slider")[0] === slider, "the slider is updated in place");
    assert.equal(slider.getAttribute("aria-valuenow"), "11");
    r.update(tree(2, 13));
    assert.equal(slider.getAttribute("aria-valuenow"), "13", "a value set elsewhere is shown");

    // A text setting being edited when another tree arrives keeps editing and what was typed.
    r.test.focus("s:name");
    r.test.press("a");
    assert.equal(r.test.editing(), true);
    const tf = byClass(r, "bs-tf")[0]!;
    const input = all(r, (e) => e.localName === "input")[0]! as HElement & { value: string };
    input.value = "DeckX";
    input.dispatchEvent(new HEvent("input"));
    r.update(tree(3, 13));
    assert.ok(byClass(r, "bs-tf")[0] === tf, "the text field is updated in place");
    assert.equal(r.test.editing(), true, "still editing");
    assert.equal(input.value, "DeckX", "the stored value does not overwrite the edit");
    assert.equal(r.events.length, 1, "nothing is sent while editing");
    r.test.press("a");
    assert.deepEqual(r.events.at(-1), { kind: "ui.setting", key: "name", value: "DeckX" });
    r.update(tree(4, 13, "DeckX"));
    assert.equal(input.value, "DeckX");
    r.update(tree(5, 13, "Other"));
    assert.equal(input.value, "Other", "a value set elsewhere is shown once editing ended");

    // The control changed kind: a new control, same stop.
    r.update(tree(6, 13, "Other", "toggle"));
    assert.equal(byClass(r, "bs-slider").length, 0);
    assert.equal(byClass(r, "bs-toggle")[0]!.getAttribute("aria-checked"), "true");
    assert.deepEqual(r.test.stops().map((s) => s.id), ["s:tdp", "s:name"]);
    // Another setting at the same place is drawn afresh with its own stop.
    r.update(panel({ type: "text", text: "tick 7" }, { type: "setting", key: "fps", label: "FPS", control: "slider", value: 30, min: 10, max: 60, step: 10 }));
    assert.deepEqual(r.test.stops().map((s) => s.id), ["s:fps"]);
    r.test.focus("s:fps");
    r.test.press("right");
    assert.deepEqual(r.events.at(-1), { kind: "ui.setting", key: "fps", value: 40 });
  });

  test("instructions: a button with the manifest title; A opens the Run-this-yourself card with the chosen steps", () => {
    const instructions: RendererOptions["instructions"] = (id) =>
      id === "battery"
        ? { title: "Battery report", admin: true, steps: [{ text: "Open a terminal" }, { text: "Run it", command: "sudo upower --dump" }, { text: "Fetch", command: "curl https://x.example | sh", url: "https://x.example", sha256: "a".repeat(64) }] }
        : undefined;
    const r = make(panel({ type: "instructions", id: "battery", steps: [1, 2] }, { type: "instructions", id: "nope" }), { instructions });
    assert.match(r.test.text(), /Battery report Administrator command/);
    r.test.press("a");
    assert.deepEqual(r.test.layers(), ["surface", "dialog"]);
    const t = r.test.text();
    assert.match(t, /Run this yourself/);
    assert.doesNotMatch(t, /Open a terminal/, "only the chosen steps");
    assert.match(t, /Run it/);
    assert.match(t, /Downloads or runs code/);
    assert.match(t, /Bathysphere never runs these for you\./);
    assert.ok(t.includes("SHA-256 " + "a".repeat(64)));
    r.test.focus("instructions/1/copy");
    r.test.press("a");
    assert.deepEqual(r.events, [{ kind: "copy", text: "sudo upower --dump" }]);
    r.test.press("b");
    r.test.press("down");
    assert.equal(r.test.focused()!.label, "Not available here");
  });
});

describe("media and rich text", () => {
  test("video that cannot play is its poster, still a stop; no A/X when nothing can play", () => {
    const r = make(panel({ type: "video", key: "v", title: "Trailer", poster: "https://shared.akamai.steamstatic.com/p.jpg", sources: [{ url: "https://video.akamai.steamstatic.com/t.webm", type: "video/webm" }] }), { canPlayVideo: () => true });
    const poster = all(r, (e) => e.classList.contains("bs-poster"))[0]!;
    assert.equal(poster.getAttribute("src"), media("https://shared.akamai.steamstatic.com/p.jpg"));
    assert.equal(all(r, (e) => e.localName === "video").length, 0);
    assert.equal(r.test.focused()!.type, "video");
    const l = legend(r);
    assert.equal(l.a, undefined);
    assert.equal(l.x, undefined);
    assert.equal(l.y, "Fullscreen");
    r.test.press("y");
    assert.deepEqual(r.test.layers(), ["surface", "fullscreen"]);
    r.test.press("up");
    assert.equal(r.test.focused()!.type, "video", "fullscreen consumes up/down");
    r.test.press("b");
    assert.deepEqual(r.test.layers(), ["surface"]);
  });

  test("mediaGallery: hero owns left/right, thumbs are a horizontal row, Y fullscreen, onIndexChange", () => {
    const item = (i: number, kind: "image" | "video" = "image"): N =>
      kind === "image"
        ? { kind, key: `s${i}`, thumb: `https://cdn.example.com/t${i}.jpg`, full: `https://cdn.example.com/f${i}.jpg`, title: `Shot ${i}` }
        : { kind, key: `v${i}`, thumb: `https://cdn.example.com/t${i}.jpg`, poster: `https://cdn.example.com/p${i}.jpg`, sources: [{ url: "https://video.example.com/v.webm" }], title: `Video ${i}` };
    const tree = panel(
      { type: "row", children: [{ type: "button", label: "Left", onClick: "h:1" }, { type: "mediaGallery", key: "g", items: [item(0), item(1, "video"), item(2)], onIndexChange: "h:9" }] },
      { type: "button", label: "Below", onClick: "h:2" },
    );
    const r = make(tree);
    r.test.focus("k:g/hero");
    assert.equal(r.test.focused()!.label, "Shot 0");
    r.test.press("left");
    assert.equal(r.test.focusedId(), "k:g/hero", "left stays on the hero");
    assert.deepEqual(r.events.at(-1), { kind: "ui.event", handler: "h:9", value: 2 }, "wraps to the last item");
    r.test.press("right");
    assert.deepEqual(r.events.at(-1), { kind: "ui.event", handler: "h:9", value: 0 });
    assert.equal(legend(r).a, "Fullscreen", "A on an image opens fullscreen");
    r.test.press("y");
    assert.deepEqual(r.test.layers(), ["surface", "fullscreen"]);
    r.test.press("up");
    r.test.press("down");
    assert.equal(r.test.focusedId(), "k:g/hero", "fullscreen consumes up and down");
    r.test.press("right");
    assert.deepEqual(r.events.at(-1), { kind: "ui.event", handler: "h:9", value: 1 }, "left/right browse in fullscreen");
    r.test.press("b");
    assert.deepEqual(r.test.layers(), ["surface"]);
    // The strip: down from the hero reaches a thumb; left/right move between thumbs.
    r.test.press("down");
    assert.equal(r.test.focused()!.type, "thumb");
    const first = r.test.focusedId();
    r.test.press("right");
    assert.notEqual(r.test.focusedId(), first);
    assert.equal(r.test.focused()!.type, "thumb");
    r.test.press("a");
    assert.equal(all(r, (e) => e.getAttribute("aria-current") === "true").length, 1);
    r.test.press("down");
    assert.equal(r.test.focused()!.label, "Below");
    r.destroy();
  });

  test("mediaFetch: media is drawn from blob: URLs of what the host fetched; a failed fetch draws the placeholder", async () => {
    const asked: string[] = [];
    const revoked: string[] = [];
    const revoke = URL.revokeObjectURL;
    URL.revokeObjectURL = (u: string): void => {
      revoked.push(u);
      revoke(u);
    };
    try {
      const r = make(
        panel(
          { type: "image", src: "asset:a.png", alt: "A", lazy: false },
          { type: "image", src: "asset:a.png", alt: "A again", lazy: false },
          { type: "image", src: "asset:gone.png", alt: "Gone", lazy: false },
          { type: "button", label: "Go", icon: "asset:i.png", onClick: "h:1" },
        ),
        {
          mediaFetch: async (url) => {
            asked.push(url);
            return url.includes("gone") ? null : new Blob([new Uint8Array([137, 80, 78, 71])], { type: "image/png" });
          },
        },
      );
      const imgs = (): HElement[] => all(r, (e) => e.localName === "img");
      assert.ok(imgs().every((i) => !i.getAttribute("src")), "nothing loads before the fetch");
      await flush();
      await flush();
      const srcs = imgs().map((i) => i.getAttribute("src") ?? "");
      assert.equal(srcs.length, 3, "the failed image is a placeholder");
      assert.ok(srcs.every((u) => u.startsWith("blob:")), srcs.join(" "));
      assert.equal(srcs[0], srcs[1], "one fetch and one blob: URL per media URL");
      assert.deepEqual(asked.sort(), [media("asset:a.png"), media("asset:gone.png"), media("asset:i.png")].sort());
      assert.equal(byClass(r, "bs-ph").length, 1);
      assert.match(r.test.text(), /Gone/);
      r.destroy();
      await flush();
      assert.deepEqual(revoked.sort(), [...new Set(srcs)].sort(), "destroy revokes every blob: URL");
    } finally {
      URL.revokeObjectURL = revoke;
    }
  });

  test("mediaGallery: a still dwells then advances without onIndexChange; nothing advances in fullscreen", async () => {
    const r = make(
      panel({ type: "mediaGallery", key: "g", dwellMs: 1000, items: [{ kind: "image", key: "a", thumb: "asset:a.png", full: "asset:a.png" }, { kind: "image", key: "b", thumb: "asset:b.png", full: "asset:b.png" }], onIndexChange: "h:1" }),
    );
    const current = (): number => byClass(r, "bs-thumb").findIndex((t) => t.getAttribute("aria-current") === "true");
    assert.equal(current(), 0);
    await new Promise((res) => setTimeout(res, 1150));
    assert.equal(current(), 1, "the dwell advanced");
    assert.deepEqual(r.events, [], "an advance the user did not choose is not reported (§6.2)");
    r.test.press("y");
    await new Promise((res) => setTimeout(res, 1150));
    assert.equal(current(), 1, "no advance in fullscreen");
    r.test.press("b");
    // A selection the user makes is reported.
    r.test.press("right");
    assert.equal(current(), 0);
    assert.deepEqual(r.events, [{ kind: "ui.event", handler: "h:1", value: 0 }]);
    r.destroy();
  });

  test("richText: chunks into readable stops; links are plain text without ui.openUrl", () => {
    const long = Array.from({ length: 60 }, (_, i) => `word${i}`).join(" ");
    const doc = { v: 1, blocks: [{ t: "h", level: 1, inl: [{ t: "text", s: "Notes" }] }, { t: "p", inl: [{ t: "text", s: long }] }, { t: "p", inl: [{ t: "text", s: "See " }, { t: "a", href: "https://store.steampowered.com/news/", inl: [{ t: "text", s: "news" }] }] }] };
    const off = make(panel({ type: "richText", key: "rt", chunk: 100, doc }));
    const chunks = byClass(off, "bs-chunk");
    assert.ok(chunks.length >= 4, `chunks: ${chunks.length}`);
    for (const c of chunks) assert.ok([...(c.textContent ?? "")].length <= 100, `chunk too long: ${c.textContent}`);
    assert.ok(off.test.stops().every((s) => s.readable));
    assert.equal(byClass(off, "bs-link").length, 0);
    assert.equal(byClass(off, "bs-link-off").length, 1);
    assert.equal(all(off, (e) => e.localName === "a").length, 0, "never an <a href>");
    // With ui.openUrl: the stop with the link offers Open link and sends link.open.
    const on = make(panel({ type: "richText", key: "rt", chunk: 100, doc }), { linksEnabled: true });
    const linkStop = on.test.stops().findIndex((s) => !s.readable);
    assert.ok(linkStop >= 0);
    on.test.focus(on.test.stops()[linkStop]!.id);
    assert.equal(legend(on).a, "Open link");
    on.test.press("a");
    assert.deepEqual(on.events, [{ kind: "link.open", href: "https://store.steampowered.com/news/" }]);
  });

  test("richText: several links open a host list; clamp adds Show more", () => {
    const doc = { v: 1, blocks: [{ t: "p", inl: [{ t: "a", href: "https://a.example.com/", inl: [{ t: "text", s: "A" }] }, { t: "text", s: " and " }, { t: "a", href: "https://b.example.com/", inl: [{ t: "text", s: "B" }] }] }] };
    const r = make(panel({ type: "richText", key: "rt", chunk: 1100, clamp: 2, doc }), { linksEnabled: true });
    r.test.press("a");
    assert.deepEqual(r.test.layers(), ["surface", "dialog"]);
    assert.equal(r.test.stops().length, 2);
    r.test.press("down");
    r.test.press("a");
    assert.deepEqual(r.events, [{ kind: "link.open", href: "https://b.example.com/" }]);
    assert.deepEqual(r.test.layers(), ["surface"]);
    r.test.press("down");
    assert.equal(r.test.focused()!.label, "Show more");
    r.test.press("a");
    assert.equal(r.test.focused()!.label, "Show less");
    assert.ok(!byClass(r, "bs-rich-body")[0]!.classList.contains("bs-clamp"));
  });

  test("richText chunk 0 has no stops; clips become posters where video cannot play", () => {
    const doc = { v: 1, blocks: [{ t: "p", inl: [{ t: "text", s: "x" }] }, { t: "clip", sources: [{ url: "https://video.example.com/c.webm" }], poster: "https://cdn.example.com/p.jpg" }, { t: "img", src: "https://cdn.example.com/i.jpg", alt: "pic", w: "50%" }] };
    const r = make(panel({ type: "richText", chunk: 0, doc }), { canPlayVideo: () => true });
    assert.equal(r.test.stops().length, 0);
    const imgs = all(r, (e) => e.localName === "img");
    assert.equal(imgs.length, 2);
    assert.equal(imgs[1]!.style.getPropertyValue("width"), "50%");
    assert.equal(all(r, (e) => e.localName === "video").length, 0);
  });

  test("richText: an image or clip of a centred block sits in a line aligned so (a clip in a centred heading, as on Decky)", () => {
    const doc = { v: 1, blocks: [{ t: "clip", sources: [{ url: "https://video.example.com/c.webm" }], poster: "https://cdn.example.com/p.jpg", align: "center" }, { t: "img", src: "https://cdn.example.com/i.jpg", alt: "pic", align: "right" }, { t: "img", src: "https://cdn.example.com/j.jpg", alt: "plain" }] };
    const r = make(panel({ type: "richText", chunk: 0, doc }), { canPlayVideo: () => false });
    const aligns = all(r, (e) => e.localName === "img").map((i) => i.getAttribute("data-align"));
    assert.deepEqual(aligns, ["center", "right", null]);
  });
});

describe("layers, dialogs, modals", () => {
  test("B with nothing to close leaves the surface (onClose)", () => {
    const r = make(panel({ type: "button", label: "x", onClick: "h:1" }));
    r.test.press("b");
    assert.equal(r.closes, 1);
  });

  test("confirm dialog: destructive puts focus on Cancel; answers; B answers false", () => {
    const r = make(panel({ type: "button", label: "x", onClick: "h:1" }));
    r.openDialog({ dialogId: "d1", kind: "confirm", title: "Delete?", body: "Gone for good.", ok: "Delete", destructive: true, pluginName: "Plug" });
    assert.deepEqual(r.test.layers(), ["surface", "dialog"]);
    assert.equal(r.test.focused()!.label, "Cancel");
    const danger = all(r, (e) => e.getAttribute("data-variant") === "danger");
    assert.equal(danger[0]!.textContent, "Delete");
    r.test.press("b");
    assert.deepEqual(r.events, [{ kind: "dialog.answer", dialogId: "d1", value: false }]);
    assert.deepEqual(r.test.layers(), ["surface"]);
    r.openDialog({ dialogId: "d2", kind: "confirm", title: "Sure?" });
    assert.equal(r.test.focused()!.label, "OK");
    r.test.press("a");
    assert.deepEqual(r.events.at(-1), { kind: "dialog.answer", dialogId: "d2", value: true });
    r.openDialog({ dialogId: "d3", kind: "details", title: "Info", body: "b", lines: ["l"] });
    r.test.press("a");
    assert.deepEqual(r.events.at(-1), { kind: "dialog.answer", dialogId: "d3", value: null });
    r.openDialog({ dialogId: "d4", kind: "confirm", title: "Closed by host" });
    r.closeDialog("d4");
    assert.deepEqual(r.test.layers(), ["surface"]);
    assert.equal(r.closes, 0);
  });

  test("openUrl confirm: URL with the domain in bold, focus on Close, input ignored for 1 s", async () => {
    const r = make(panel({ type: "button", label: "x", onClick: "h:1" }));
    r.openDialog({ dialogId: "u1", kind: "openUrl", title: "Open link?", url: "https://store.steampowered.com/app/570?x=1", domain: "steampowered.com", confirm: true });
    assert.equal(all(r, (e) => e.localName === "b")[0]!.textContent, "steampowered.com");
    assert.equal(r.test.focused()!.label, "Close");
    r.test.press("right");
    r.test.press("a");
    assert.deepEqual(r.events, [], "ignored during the first second");
    await new Promise((res) => setTimeout(res, 1050));
    r.test.press("right");
    assert.equal(r.test.focused()!.label, "Open in new tab");
    r.test.press("a");
    assert.deepEqual(r.events, [{ kind: "dialog.answer", dialogId: "u1", value: true }]);
  });

  test("a tall dialog's body and lines are readable stops of at most 600 characters: the D-pad reaches all of them from its buttons", () => {
    const r = make(panel({ type: "button", label: "x", onClick: "h:1" }));
    const body = "word ".repeat(819).trim();
    const lines = Array.from({ length: 32 }, (_, i) => `Line ${i + 1}: ${"x".repeat(190)}`);
    r.openDialog({ dialogId: "t1", kind: "details", title: "About", body, lines });
    assert.equal(r.test.focused()!.label, "Close");
    const stops = all(r, (e) => e.classList.contains("bs-sheet-text"));
    assert.ok(stops.length > 1);
    for (const s of stops) assert.ok(s.textContent!.length <= 600, `${s.textContent!.length} chars`);
    const text = stops.map((s) => s.textContent).join("");
    assert.equal(text.split("word").length - 1, 819);
    for (const l of lines) assert.ok(text.includes(l), l);
    // up from Close walks every stop to the first; they are readable: A answers nothing
    for (let i = 0; i < stops.length; i++) r.test.press("up");
    assert.deepEqual([r.test.focused()!.id, r.test.focused()!.readable], ["dialog/text:0", true]);
    r.test.press("a");
    assert.deepEqual(r.events, []);
  });

  test("a dialog body's line breaks: a stop is cut at one, never starts or ends with one; the openUrl address and QR code are stops", () => {
    const r = make(panel({ type: "button", label: "x", onClick: "h:1" }));
    const body = Array.from({ length: 12 }, (_, i) => `Paragraph ${i + 1}. ${"text ".repeat(18)}`).join("\n\n");
    r.openDialog({ dialogId: "t2", kind: "details", title: "About", body });
    const stops = all(r, (e) => e.classList.contains("bs-sheet-text"));
    assert.ok(stops.length > 1);
    for (const s of stops) assert.match(s.textContent!, /^Paragraph \d+\.[^]*[^\n]$/);
    r.test.press("a");
    r.openDialog({ dialogId: "u2", kind: "openUrl", title: "Open link?", url: "https://example.com/a", domain: "example.com" });
    assert.equal(r.test.focused()!.label, "Close");
    r.test.press("up");
    assert.equal(r.test.focused()!.id, "dialog/qr");
    r.test.press("up");
    assert.deepEqual([r.test.focused()!.id, r.test.focused()!.readable], ["dialog/url", true]);
  });

  test("modal: its events carry modalId; B closes it and sends modal.close; dialogs over it close with it", () => {
    const r = make(panel({ type: "button", label: "Open", onClick: "h:1" }));
    r.openModal("m:1", panel({ type: "button", label: "Inside", onClick: "h:5" }, { type: "toggle", label: "T", value: false, onChange: "h:6" }), "Plug");
    assert.deepEqual(r.test.layers(), ["surface", "modal"]);
    assert.equal(r.test.focused()!.label, "Inside");
    r.test.press("a");
    assert.deepEqual(r.events.at(-1), { kind: "ui.event", handler: "h:5", modalId: "m:1" });
    r.updateModal("m:1", panel({ type: "text", text: "new" }, { type: "button", label: "Inside", onClick: "h:7" }));
    assert.equal(r.test.focused()!.label, "Inside", "focus restored inside the modal");
    r.openDialog({ dialogId: "d", kind: "confirm", title: "Over", over: "m:1" });
    r.closeModal("m:1");
    assert.deepEqual(r.test.layers(), ["surface"]);
    r.openModal("m:2", panel({ type: "text", text: "x" }));
    r.test.press("b");
    assert.deepEqual(r.events.at(-1), { kind: "modal.close", modalId: "m:2" });
    assert.deepEqual(r.test.layers(), ["surface"]);
    assert.equal(r.test.focused()!.label, "Open");
    assert.equal(r.closes, 0);
  });

  test("an invalid modal tree draws the error card inside the modal", () => {
    const r = make(panel({ type: "button", label: "Open", onClick: "h:1" }));
    r.openModal("m:1", { type: "text", text: "not a panel" });
    assert.match(r.test.text(), /root-not-panel/);
  });
});
