// SPDX-License-Identifier: MIT
import assert from "node:assert/strict";
import { describe, test } from "node:test";
import {
  asset,
  hostnameProblem,
  ICON_NAMES,
  isElement,
  isHandlerId,
  LIMITS,
  mediaUrlProblem,
  NODE_TYPES,
  serializeTree,
  toWellFormed,
  treeContextFromManifest,
  TreeError,
  ui,
  validateWireTree,
  webUrlProblem,
} from "@bathysphere/sdk";

const noop = (): void => {};

describe("ui builders", () => {
  test("containers take optional props and variadic children", () => {
    assert.deepEqual(ui.panel(), { type: "panel" });
    assert.deepEqual(ui.panel({ title: "T" }), { type: "panel", title: "T" });
    assert.deepEqual(ui.panel({ title: "T" }, ui.text("a"), ui.divider()), {
      type: "panel",
      title: "T",
      children: [{ type: "text", text: "a" }, { type: "divider" }],
    });
    // No props: first argument is a child.
    assert.deepEqual(ui.column(ui.text("a"), [ui.text("b"), [ui.spacer()]]), {
      type: "column",
      children: [{ type: "text", text: "a" }, { type: "text", text: "b" }, { type: "spacer" }],
    });
    assert.deepEqual(ui.row({ gap: 2, align: "center", key: 5 }, "x"), {
      type: "row",
      gap: 2,
      align: "center",
      key: "5",
      children: [{ type: "text", text: "x" }],
    });
  });

  test("children: null/false/true dropped, strings merged into text nodes, children prop merged", () => {
    const show = false;
    assert.deepEqual(ui.section({ title: "S" }, show && ui.text("hidden"), null, undefined, true, "Hello ", "world", 3, ui.badge("b")), {
      type: "section",
      title: "S",
      children: [
        { type: "text", text: "Hello world3" },
        { type: "badge", text: "b" },
      ],
    });
    assert.deepEqual(ui.column({ children: ui.text("a") }, ui.text("b")), {
      type: "column",
      children: [{ type: "text", text: "a" }, { type: "text", text: "b" }],
    });
  });

  test("text and badge: positional or props form; undefined props are dropped", () => {
    assert.deepEqual(ui.text("Hi"), { type: "text", text: "Hi" });
    assert.deepEqual(ui.text(42, { variant: "mono" }), { type: "text", text: "42", variant: "mono" });
    assert.deepEqual(ui.text({ text: "Hi", variant: undefined, wrap: true }), { type: "text", text: "Hi", wrap: true });
    assert.deepEqual(ui.badge("New", { tone: "good" }), { type: "badge", text: "New", tone: "good" });
    assert.deepEqual(ui.badge({ text: "x", key: "k" }), { type: "badge", text: "x", key: "k" });
  });

  test("every node type of SPEC §6 has a builder producing exactly its props", () => {
    const cases: Record<string, [unknown, unknown]> = {
      panel: [ui.panel({ title: "P" }), { type: "panel", title: "P" }],
      section: [ui.section({ title: "S" }), { type: "section", title: "S" }],
      row: [ui.row({ gap: 0 }), { type: "row", gap: 0 }],
      column: [ui.column({ align: "end" }), { type: "column", align: "end" }],
      text: [ui.text("t", { variant: "caption", wrap: false }), { type: "text", text: "t", variant: "caption", wrap: false }],
      image: [ui.image({ src: asset("assets/a.png"), alt: "A", width: 64, height: 32 }), { type: "image", src: "asset:assets/a.png", alt: "A", width: 64, height: 32 }],
      divider: [ui.divider(), { type: "divider" }],
      spacer: [ui.spacer({ key: "s" }), { type: "spacer", key: "s" }],
      progress: [ui.progress({ value: null, label: "busy" }), { type: "progress", value: null, label: "busy" }],
      badge: [ui.badge("b", { tone: "warn" }), { type: "badge", text: "b", tone: "warn" }],
      button: [ui.button({ label: "B", icon: "asset:i.png", variant: "danger", disabled: true, onClick: noop }), { type: "button", label: "B", icon: "asset:i.png", variant: "danger", disabled: true, onClick: noop }],
      toggle: [ui.toggle({ label: "T", description: "d", value: true, disabled: false, onChange: noop }), { type: "toggle", label: "T", description: "d", value: true, disabled: false, onChange: noop }],
      slider: [
        ui.slider({ label: "S", min: 0, max: 10, step: 2, value: 4, valueLabel: "4 W", notches: [{ value: 0, label: "min" }], onChange: noop }),
        { type: "slider", label: "S", min: 0, max: 10, step: 2, value: 4, valueLabel: "4 W", notches: [{ value: 0, label: "min" }], onChange: noop },
      ],
      select: [ui.select({ label: "M", options: [{ value: "a", label: "A" }], value: "a", onChange: noop }), { type: "select", label: "M", options: [{ value: "a", label: "A" }], value: "a", onChange: noop }],
      textField: [ui.textField({ label: "N", value: "", placeholder: "name", secret: true, onSubmit: noop }), { type: "textField", label: "N", value: "", placeholder: "name", secret: true, onSubmit: noop }],
      list: [ui.list(ui.listItem({ label: "a" })), { type: "list", children: [{ type: "listItem", label: "a" }] }],
      listItem: [ui.listItem({ label: "L", description: "d", icon: "asset:x.png", trailing: "3 h", onClick: noop }), { type: "listItem", label: "L", description: "d", icon: "asset:x.png", trailing: "3 h", onClick: noop }],
      tabs: [
        ui.tabs({ tabs: [{ id: "a", label: "A" }, { id: "b", label: "B" }], value: "a", onChange: noop }, ui.text("A content")),
        { type: "tabs", tabs: [{ id: "a", label: "A" }, { id: "b", label: "B" }], value: "a", onChange: noop, children: [{ type: "text", text: "A content" }] },
      ],
      code: [ui.code("upower --dump", { copy: false }), { type: "code", text: "upower --dump", copy: false }],
      callout: [ui.callout("Restart Steam.", { title: "Heads up", tone: "warn", focusStop: true }), { type: "callout", text: "Restart Steam.", title: "Heads up", tone: "warn", focusStop: true }],
      instructions: [ui.instructions({ id: "report", steps: [0, 2] }), { type: "instructions", id: "report", steps: [0, 2] }],
      setting: [ui.setting("fontSize"), { type: "setting", key: "fontSize" }],
      video: [
        ui.video({ key: "trailer", poster: asset("assets/p.png"), sources: [{ url: "https://video.akamai.steamstatic.com/a.webm", type: "video/webm" }], autoplay: "off", loop: true }),
        { type: "video", key: "trailer", poster: "asset:assets/p.png", sources: [{ url: "https://video.akamai.steamstatic.com/a.webm", type: "video/webm" }], autoplay: "off", loop: true },
      ],
      richText: [ui.richText("**hi**", { format: "markdown", clamp: 4, chunk: 0 }), { type: "richText", html: "**hi**", format: "markdown", clamp: 4, chunk: 0 }],
      mediaGallery: [
        ui.mediaGallery({ key: "shots", items: [{ kind: "image", key: "a", thumb: asset("assets/t.png"), full: asset("assets/f.png") }], dwellMs: 3000, onIndexChange: noop }),
        { type: "mediaGallery", key: "shots", items: [{ kind: "image", key: "a", thumb: "asset:assets/t.png", full: "asset:assets/f.png" }], dwellMs: 3000, onIndexChange: noop },
      ],
      card: [ui.card({ tone: "good", clampLines: 3 }, ui.text("in card")), { type: "card", tone: "good", clampLines: 3, children: [{ type: "text", text: "in card" }] }],
      chips: [ui.chips({ value: "a", options: [{ value: "a", label: "A" }], onChange: noop }), { type: "chips", value: "a", options: [{ value: "a", label: "A" }], onChange: noop }],
      skeleton: [ui.skeleton({ shape: "bars", count: 2 }), { type: "skeleton", shape: "bars", count: 2 }],
      tags: [ui.tags(["Indie", "Co-op"]), { type: "tags", items: ["Indie", "Co-op"] }],
      field: [ui.field({ label: "Size", value: "12 GB" }), { type: "field", label: "Size", value: "12 GB" }],
    };
    assert.deepEqual(Object.keys(cases).sort(), [...NODE_TYPES].sort());
    for (const [type, [actual, expected]] of Object.entries(cases)) {
      assert.deepEqual(actual, expected, type);
      assert.ok(isElement(actual), type);
    }
  });

  test("invalid children and props throw TypeError", () => {
    assert.throws(() => ui.list(ui.text("not an item") as any), /<list> children must be <listItem>/);
    assert.throws(() => ui.list("text" as any), /<list> children must be <listItem>/);
    assert.throws(() => ui.panel({}, { type: "bogus" } as any), /unknown UI node type "bogus"/);
    assert.throws(() => ui.panel({}, (() => {}) as any), /invalid child/);
    assert.throws(() => ui.text({} as any), /needs a "text" prop/);
    assert.throws(() => ui.richText({} as any), /needs a "html" prop/);
    assert.deepEqual(ui.card({}, "x", ui.text("y")).children, [{ type: "text", text: "x" }, { type: "text", text: "y" }]);
    assert.throws(() => (ui as any).skeleton({ shape: "lines", children: ["x"] }), /does not take children/);
    assert.throws(() => ui.button({ onClick: noop } as any), /needs a "label" prop/);
    assert.throws(() => ui.row({ key: {} as any }), /key must be a string or a finite number/);
    const cyclic: any[] = [];
    cyclic.push(cyclic);
    assert.throws(() => ui.column(cyclic), /nested too deeply/);
  });

  test("asset() builds asset: refs and rejects paths outside the package", () => {
    assert.equal(asset("assets/icon.png"), "asset:assets/icon.png");
    assert.equal(asset("./assets/icon.png"), "asset:assets/icon.png");
    assert.equal(asset("icon.png"), "asset:icon.png");
    assert.equal(ui.asset("a/b-c_d.webp"), "asset:a/b-c_d.webp");
    for (const bad of ["", "/etc/passwd", "../x.png", "assets/../../x", "a//b.png", "a/./b.png", "assets/ space.png", "C:\\x.png", "assets/", "ä.png", ".hidden.png", "assets/.x.png", `${"a".repeat(253)}.png`]) {
      assert.throws(() => asset(bad), TypeError, JSON.stringify(bad));
    }
    assert.throws(() => asset(5 as any), TypeError);
  });
});

describe("serializeTree", () => {
  test("maps handlers to ids, keeps data props, and reports size", () => {
    let n = 100;
    const onClick = (): void => {};
    const s = serializeTree(
      ui.panel({ title: "x" }, ui.button({ label: "a", onClick }), ui.button({ label: "b", onClick }), ui.toggle({ label: "t", value: false, onChange: noop })),
      () => ++n,
    );
    assert.deepEqual(s.tree, {
      type: "panel",
      title: "x",
      children: [
        { type: "button", label: "a", onClick: "h:101" },
        { type: "button", label: "b", onClick: "h:101" },
        { type: "toggle", label: "t", value: false, onChange: "h:102" },
      ],
    });
    assert.equal(s.handlers.size, 2);
    assert.equal(s.handlers.get("h:101"), onClick);
    assert.equal(s.nodes, 4);
    assert.equal(s.bytes, Buffer.byteLength(JSON.stringify(s.tree)));
  });

  test("copies prop data so later mutation does not change the sent tree", () => {
    const options = [{ value: "a", label: "A" }];
    const s = serializeTree(ui.panel({}, ui.select({ label: "s", options, value: "a", onChange: noop })));
    options[0]!.label = "changed";
    assert.equal((s.tree as any).children[0].options[0].label, "A");
  });

  test("hand-written node literals are accepted and checked", () => {
    const s = serializeTree({ type: "panel", children: [{ type: "text", text: "a" }, null as any, { type: "#fragment", children: [{ type: "divider" }] } as any] } as any);
    assert.deepEqual(s.tree, { type: "panel", children: [{ type: "text", text: "a" }, { type: "divider" }] });
    const inPanel = (node: unknown) => ({ type: "panel", children: [node] }) as any;
    assert.throws(() => serializeTree({ type: "panel", children: ["bare"] } as any), /bare strings are not nodes/);
    assert.throws(() => serializeTree(inPanel({ type: "list", children: [{ type: "text", text: "x" }] })), /list children must be listItem/);
    assert.throws(() => serializeTree({ type: "panel", children: "x" } as any), /children must be an array/);
    assert.throws(() => serializeTree(inPanel({ type: "widget" })), /unknown (UI )?node type "widget"/);
    assert.throws(() => serializeTree(inPanel({ type: "text", text: "a", key: 1 })), /key must be a string/);
    assert.throws(() => serializeTree(inPanel({ type: "text", text: "a", extra: new Date() })), /plain JSON data/);
    assert.throws(() => serializeTree(inPanel({ type: "text", text: "a", extra: 1n })), /bigint cannot be sent/);
  });

  test("the host's structural rules: panel root, panel nowhere else, known props, required props", () => {
    const code = (fn: () => unknown, expected: string, pointer?: string) =>
      assert.throws(fn, (e: unknown) => e instanceof TreeError && e.code === expected && (pointer === undefined || e.pointer === pointer));
    code(() => serializeTree(ui.section({ title: "Notes" }, ui.text("none"))), "root-not-panel", "");
    assert.throws(() => serializeTree(ui.column({})), /wrap the tree in ui.panel/);
    code(() => serializeTree(ui.panel({}, ui.panel())), "panel-not-root", "/children/0");
    code(() => serializeTree(ui.panel({}, { type: "text", text: "a", color: "red" } as any)), "unknown-prop", "/children/0/color");
    code(() => serializeTree(ui.panel({}, { type: "button", label: "a" } as any)), "missing-prop", "/children/0");
    code(() => serializeTree(ui.panel({}, ui.text("a", { variant: "loud" as any }))), "invalid-prop", "/children/0/variant");
    code(() => serializeTree(ui.panel({}, ui.row({ gap: 5 as any }))), "invalid-prop", "/children/0/gap");
    code(() => serializeTree(ui.panel({}, ui.slider({ label: "s", min: 5, max: 5, step: 1, value: 5, onChange: noop }))), "invalid-prop", "/children/0/max");
    code(() => serializeTree(ui.panel({}, ui.slider({ label: "s", min: 0, max: 5, step: 0, value: 1, onChange: noop }))), "invalid-prop", "/children/0/step");
    code(() => serializeTree(ui.panel({}, ui.progress({ value: 1.5 }))), "invalid-prop", "/children/0/value");
    code(() => serializeTree(ui.panel({}, ui.image({ src: "asset:assets/a.gif", alt: "" }))), "invalid-prop", "/children/0/src");
    code(() => serializeTree(ui.panel({}, ui.image({ src: "data:image/png;base64,AAA", alt: "" }))), "invalid-prop", "/children/0/src");
    code(() => serializeTree(ui.panel({}, ui.image({ src: "data:image/png;base64,", alt: "" }))), "invalid-prop", "/children/0/src");
  });

  test("null props are left out (except progress.value), lone surrogates become U+FFFD", () => {
    const s = serializeTree(
      ui.panel(
        { title: null as any, key: null as any },
        ui.button({ label: "a", icon: null as any, variant: undefined, onClick: noop }),
        ui.progress({ value: null }),
        ui.text("😀".slice(0, 1) + "ok" + "😀".slice(1)),
      ),
      () => 1,
    );
    assert.deepEqual(s.tree, {
      type: "panel",
      children: [
        { type: "button", label: "a", onClick: "h:1" },
        { type: "progress", value: null },
        { type: "text", text: "\uFFFDok\uFFFD" },
      ],
    });
    assert.equal(toWellFormed("a😀b"), "a😀b");
    assert.equal(toWellFormed("\uDC00\uD800"), "\uFFFD\uFFFD");
    assert.doesNotThrow(() => JSON.parse(JSON.stringify(s.tree)));
  });

  test("handler props count per use: one function on 501 buttons is over the limit", () => {
    const one = () => {};
    serializeTree(ui.panel({}, Array.from({ length: LIMITS.maxHandlers }, () => ui.button({ label: "b", onClick: one }))));
    assert.throws(
      () => serializeTree(ui.panel({}, Array.from({ length: LIMITS.maxHandlers + 1 }, () => ui.button({ label: "b", onClick: one })))),
      (e: unknown) => e instanceof TreeError && e.code === "too-many-handlers" && e.pointer === "/children/500/onClick",
    );
  });

  test("handler ids: the host accepts any JavaScript safe integer", () => {
    assert.ok(isHandlerId("h:0") && isHandlerId("h:7") && isHandlerId(`h:${Number.MAX_SAFE_INTEGER}`) && isHandlerId("h:1000000000"));
    for (const bad of ["h:", "h:01", "h:-1", "h:1.5", "H:1", "h:9007199254740992", "h:10000000000000000", " h:1", 7]) {
      assert.equal(isHandlerId(bad), false, String(bad));
    }
    // A plugin process whose counter has passed 9 digits still renders.
    const s = serializeTree(ui.panel({}, ui.button({ label: "b", onClick: noop })), () => 4_000_000_000);
    assert.equal((s.tree as any).children[0].onClick, "h:4000000000");
    assert.throws(() => serializeTree(ui.panel({}, ui.button({ label: "b", onClick: noop })), () => 2 ** 53), /invalid handler id/);
  });

  test("validateWireTree reports host codes and pointers and returns stats", () => {
    assert.deepEqual(validateWireTree({ type: "panel", children: [{ type: "button", label: "b", onClick: "h:1" }] }), {
      nodes: 2,
      depth: 2,
      handlers: 1,
      bytes: Buffer.byteLength(JSON.stringify({ type: "panel", children: [{ type: "button", label: "b", onClick: "h:1" }] })),
      richTexts: 0,
      remoteImages: 0,
    });
    // Keys are checked in code point order, like the host's JSON maps.
    assert.throws(
      () => validateWireTree({ type: "panel", children: [{ zeta: 1, type: "text", alpha: 2, text: "x" }] }),
      (e: unknown) => e instanceof TreeError && e.pointer === "/children/0/alpha",
    );
    assert.throws(() => validateWireTree([]), (e: unknown) => e instanceof TreeError && e.code === "not-an-object" && e.pointer === "");
    assert.throws(() => validateWireTree({ type: "panel", title: null }), (e: unknown) => e instanceof TreeError && e.code === "invalid-prop" && e.pointer === "/title");
  });

  test("limits: nodes, depth, handlers, strings (in UTF-8 bytes), tree size, image data", () => {
    const at = (fn: () => unknown, re: RegExp) => assert.throws(fn, (e: unknown) => e instanceof TreeError && re.test(e.message));
    const p = (...children: any[]) => ui.panel({}, ...children);
    // Exactly at the limits passes.
    serializeTree(ui.panel({}, Array.from({ length: LIMITS.maxNodes - 1 }, () => ui.divider())));
    let deep: any = ui.text("leaf");
    for (let i = 2; i < LIMITS.maxDepth; i++) deep = ui.column({}, deep);
    serializeTree(p(deep));
    serializeTree(ui.panel({}, Array.from({ length: LIMITS.maxHandlers }, () => ui.button({ label: "b", onClick: () => {} }))));
    serializeTree(p(ui.text("x".repeat(LIMITS.maxStringBytes))));
    // One over fails.
    at(() => serializeTree(ui.panel({}, Array.from({ length: LIMITS.maxNodes }, () => ui.divider()))), /more than 2000 nodes/);
    at(() => serializeTree(p(ui.column({}, deep))), /deeper than 32 levels/);
    at(() => serializeTree(ui.panel({}, Array.from({ length: LIMITS.maxHandlers + 1 }, () => ui.button({ label: "b", onClick: () => {} })))), /more than 500 handlers/);
    at(() => serializeTree(p(ui.text("é".repeat(LIMITS.maxStringBytes / 2 + 1)))), /longer than 4096 bytes/);
    at(() => serializeTree(p(ui.select({ label: "s", options: [{ value: "v", label: "x".repeat(5000) }], value: "v", onChange: noop }))), /select\[0\]\.options\[0\]\.label/);
    // Many 4 KB strings exceed 512 KB in total.
    at(() => serializeTree(ui.panel({}, Array.from({ length: 140 }, () => ui.text("y".repeat(4000))))), /tree is \d+ bytes; at most 524288/);
    // Image sources.
    const okData = `data:image/webp;base64,${"A".repeat(1000)}`;
    serializeTree(p(ui.image({ src: okData, alt: "" })));
    at(() => serializeTree(p(ui.image({ src: `data:image/png;base64,${"A".repeat(LIMITS.maxImageDataBytes)}`, alt: "" }))), /longer than 262144 bytes/);
    at(() => serializeTree(p(ui.image({ src: "data:image/gif;base64,AAAA", alt: "" }))), /png\|jpeg\|webp/);
    at(() => serializeTree(p(ui.image({ src: "data:text/html,<b>", alt: "" }))), /png\|jpeg\|webp/);
    at(() => serializeTree(p(ui.image({ src: "file:///etc/x.png", alt: "" }))), /invalid `src`/);
    at(() => serializeTree(p(ui.image({ src: "asset:", alt: "" }))), /asset must be a package path/);
  });

  test("error messages carry the node path", () => {
    try {
      serializeTree(ui.panel({}, ui.section({}, ui.text("ok"), ui.progress({ value: Infinity }))));
      assert.fail("should throw");
    } catch (e) {
      assert.ok(e instanceof TreeError);
      assert.equal(e.path, "panel/section[0]/progress[1].value");
    }
  });
});

// ---------------------------------------------------------------------------------------------
// SPEC v1.1 rules (§6.1–§6.3). Each invalid case breaks exactly one rule; code and pointer are
// what bathys_proto::ui::validate_tree reports (the shared fixtures pin the same cases).

const H = "h:1";
const panelOf = (...children: unknown[]) => ({ type: "panel", children });
const PNG = "data:image/png;base64,iVBORw0KGgo=";
const IMG = "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/570/header.jpg";
const VID = "https://video.akamai.steamstatic.com/store_trailers/570/movie480.webm";

describe("validateWireTree: v1.1 nodes and props", () => {
  const valid: Array<[string, unknown]> = [
    ["text with only a date", panelOf({ type: "text", date: 1795996800, dateStyle: "long" })],
    ["text with only a number", panelOf({ type: "text", number: -1234.565 })],
    ["text with {} and a number", panelOf({ type: "text", text: "Size: {} GB", number: 12.5, tone: "good", focusStop: true, icon: "info" })],
    ["text with an asset icon", panelOf({ type: "text", text: "x", icon: "asset:assets/i.webp" })],
    ["date at both ends", panelOf({ type: "text", date: 0 }, { type: "text", date: LIMITS.maxDate })],
    ["collapsible section with a key", panelOf({ type: "section", key: "adv", title: "Advanced", subtitle: "More", collapsible: true, defaultOpen: false, onToggle: H })],
    ["row wrap", panelOf({ type: "row", wrap: true })],
    ["progress tone", panelOf({ type: "progress", value: null, tone: "bad" })],
    ["badge icon", panelOf({ type: "badge", text: "b", icon: "deck-verified" })],
    ["button details, actionLabel and actions", panelOf({ type: "button", label: "b", onClick: H, details: { title: "T", body: "B", lines: ["l1", "l2"] }, actionLabel: "Run", actions: { secondary: { label: "Edit", handler: "h:2" } } })],
    ["toggle actions options", panelOf({ type: "toggle", label: "t", value: true, onChange: H, actions: { options: { label: "More", handler: "h:2" } } })],
    ["slider details", panelOf({ type: "slider", label: "s", min: 0, max: 10, step: 1, value: 10, notches: [{ value: 0, label: "0" }, { value: 10, label: "10" }], onChange: H, details: { title: "T", body: "B" } })],
    ["select actionLabel", panelOf({ type: "select", label: "s", options: [{ value: "a", label: "A" }], value: "a", onChange: H, actionLabel: "Pick" })],
    ["listItem date into description", panelOf({ type: "list", children: [{ type: "listItem", label: "l", description: "Played {}", date: 1700000000, tone: "warn", actions: { secondary: { label: "X", handler: H } } }] })],
    ["listItem number without description", panelOf({ type: "list", children: [{ type: "listItem", label: "l", number: 3 }] })],
    ["code with copy and LF/TAB", panelOf({ type: "code", text: "a\tb\nc" })],
    ["code without copy may hold controls", panelOf({ type: "code", text: "a\u0001​", copy: false })],
    ["callout", panelOf({ type: "callout", title: "t".repeat(80), text: "x", tone: "warn", focusStop: true })],
    ["instructions", panelOf({ type: "instructions", id: "x", steps: [0, 11] })],
    ["setting", panelOf({ type: "setting", key: "fontSize" })],
    ["setting keys are setting keys, not node keys (no uniqueness)", panelOf({ type: "setting", key: "fontSize" }, { type: "setting", key: "fontSize" }, { type: "text", text: "t", key: "fontSize" })],
    ["integral floats are integers", panelOf({ type: "skeleton", shape: "lines", count: 2.0 }, { type: "text", date: 5.0 })],
    ["image remote, srcFull, fit, aspect, lazy, zoomable", panelOf({ type: "image", src: IMG, alt: "", srcFull: PNG, fit: "cover", aspect: "16:9", lazy: false, zoomable: true })],
    ["image size", panelOf({ type: "image", src: "asset:a.png", alt: "", size: "hero" })],
    ["image dimensions at the limits", panelOf({ type: "image", src: "asset:a.png", alt: "", width: 1, height: 4096 })],
    ["image remote URL with an explicit query and fragment", panelOf({ type: "image", src: `${IMG}?t=1#x`, alt: "" })],
    ["video", panelOf({ type: "video", key: "v", title: "Trailer", poster: IMG, sources: [{ url: VID, type: "video/webm" }], dash: "https://video.akamai.steamstatic.com/x/dash.mpd", autoplay: "muted", loop: false })],
    ["richText", panelOf({ type: "richText", html: "<p>Hi</p>", format: "html", chunk: 80, clamp: 50 })],
    ["richText chunk 0 and 2000", panelOf({ type: "richText", html: "a", chunk: 0 }, { type: "richText", html: "b", chunk: 2000 })],
    ["mediaGallery", panelOf({ type: "mediaGallery", key: "g", items: [{ kind: "image", key: "a", thumb: PNG, full: IMG, title: "A" }, { kind: "video", key: "b", thumb: PNG, poster: IMG, sources: [{ url: VID }], dash: "https://video.akamai.steamstatic.com/d.mpd" }], dwellMs: 1000, startIndex: 1, onIndexChange: H })],
    ["card (focusable) with non-focusable children", panelOf({ type: "card", onClick: H, tone: "good", clampLines: 20, actionLabel: "Open", children: [{ type: "text", text: "t" }, { type: "button", label: "b", onClick: "h:2", disabled: true }, { type: "code", text: "c", copy: false }] })],
    ["card (not focusable) with a button", panelOf({ type: "card", children: [{ type: "button", label: "b", onClick: H }] })],
    ["chips", panelOf({ type: "chips", value: "b", options: [{ value: "a", label: "A" }, { value: "b", label: "B".repeat(32) }], onChange: H })],
    ["skeleton", panelOf({ type: "skeleton", shape: "lines", count: 12 })],
    ["tags", panelOf({ type: "tags", items: ["x".repeat(64)] })],
    ["field with value, date or number", panelOf({ type: "field", label: "l".repeat(80), value: "v" }, { type: "field", label: "l", date: 5 }, { type: "field", label: "l", value: "~{}~", number: 1 })],
    ["keys unique across the tree", panelOf({ type: "text", text: "a", key: "a" }, { type: "column", key: "b", children: [{ type: "text", text: "c", key: "c" }] })],
    ["chars count scalar values", panelOf({ type: "button", label: "b", onClick: H, actionLabel: "😀".repeat(32) })],
  ];
  for (const [name, tree] of valid) {
    test(`valid: ${name}`, () => {
      assert.doesNotThrow(() => validateWireTree(tree), name);
    });
  }

  // [name, tree, code, pointer]
  const invalid: Array<[string, unknown, string, string]> = [
    ["text with neither text, date nor number", panelOf({ type: "text", variant: "muted" }), "invalid-prop", "/children/0"],
    ["dateStyle without date", panelOf({ type: "text", text: "t", dateStyle: "long" }), "invalid-prop", "/children/0/dateStyle"],
    ["dateStyle with a number", panelOf({ type: "field", label: "l", number: 1, dateStyle: "short" }), "invalid-prop", "/children/0/dateStyle"],
    ["text date and number together", panelOf({ type: "text", date: 1, number: 2 }), "invalid-prop", "/children/0/number"],
    ["text {} missing with a date", panelOf({ type: "text", text: "Updated", date: 1 }), "invalid-prop", "/children/0/text"],
    ["text {} twice with a number", panelOf({ type: "text", text: "{} {}", number: 1 }), "invalid-prop", "/children/0/text"],
    ["date not an integer", panelOf({ type: "text", date: 1.5 }), "invalid-prop", "/children/0/date"],
    ["date negative", panelOf({ type: "text", date: -1 }), "invalid-prop", "/children/0/date"],
    ["date after 9999", panelOf({ type: "text", date: LIMITS.maxDate + 1 }), "invalid-prop", "/children/0/date"],
    ["dateStyle unknown", panelOf({ type: "text", date: 1, dateStyle: "full" }), "invalid-prop", "/children/0/dateStyle"],
    ["number not a number", panelOf({ type: "text", number: "1" }), "invalid-prop", "/children/0/number"],
    ["tone unknown", panelOf({ type: "text", text: "t", tone: "info" }), "invalid-prop", "/children/0/tone"],
    ["icon unknown name", panelOf({ type: "button", label: "b", onClick: H, icon: "rocket" }), "invalid-prop", "/children/0/icon"],
    ["icon asset not an image", panelOf({ type: "badge", text: "b", icon: "asset:assets/i.svg" }), "invalid-prop", "/children/0/icon"],
    ["icon on progress", panelOf({ type: "progress", value: 0, icon: "info" }), "unknown-prop", "/children/0/icon"],
    ["collapsible section without a key", panelOf({ type: "section", collapsible: true }), "missing-prop", "/children/0"],
    ["video without a key", panelOf({ type: "video", poster: PNG, sources: [{ url: VID }] }), "missing-prop", "/children/0"],
    ["mediaGallery without a key", panelOf({ type: "mediaGallery", items: [{ kind: "image", key: "a", thumb: PNG, full: PNG }] }), "missing-prop", "/children/0"],
    ["setting without a key", panelOf({ type: "setting" }), "missing-prop", "/children/0"],
    ["duplicate key", panelOf({ type: "text", text: "a", key: "k" }, { type: "row", children: [{ type: "divider", key: "k" }] }), "duplicate-key", "/children/1/children/0/key"],
    ["focusable node in a card with onClick", panelOf({ type: "card", onClick: H, children: [{ type: "button", label: "b", onClick: "h:2" }] }), "focusable-in-card", "/children/0/children/0"],
    // The host names the card's child that holds the focusable node.
    ["focusable node deep in a card with details", panelOf({ type: "card", details: { title: "t", body: "b" }, children: [{ type: "text", text: "ok" }, { type: "column", children: [{ type: "code", text: "c" }] }] }), "focusable-in-card", "/children/0/children/1"],
    ["focusable in a plain card inside a focusable card", panelOf({ type: "card", onClick: H, children: [{ type: "card", children: [{ type: "chips", value: "a", options: [{ value: "a", label: "A" }], onChange: "h:2" }] }] }), "focusable-in-card", "/children/0/children/0"],
    ["focusable card in a card with actions", panelOf({ type: "card", actions: { secondary: { label: "x", handler: H } }, children: [{ type: "card", onClick: "h:2" }] }), "focusable-in-card", "/children/0/children/0"],
    ["text focus stop in a focusable card", panelOf({ type: "card", onClick: H, children: [{ type: "text", text: "t", focusStop: true }] }), "focusable-in-card", "/children/0/children/0"],
    ["children on chips", panelOf({ type: "chips", value: "a", options: [{ value: "a", label: "A" }], onChange: H, children: [{ type: "divider" }] }), "children-not-allowed", "/children/0/children"],
    ["details not an object", panelOf({ type: "button", label: "b", onClick: H, details: "x" }), "invalid-prop", "/children/0/details"],
    ["details without body", panelOf({ type: "button", label: "b", onClick: H, details: { title: "t" } }), "invalid-prop", "/children/0/details"],
    ["details without title", panelOf({ type: "button", label: "b", onClick: H, details: { body: "b" } }), "invalid-prop", "/children/0/details"],
    ["details body not a string", panelOf({ type: "button", label: "b", onClick: H, details: { title: "t", body: 1 } }), "invalid-prop", "/children/0/details/body"],
    ["details empty body", panelOf({ type: "button", label: "b", onClick: H, details: { title: "t", body: "" } }), "invalid-prop", "/children/0/details/body"],
    ["details title over 80 chars", panelOf({ type: "button", label: "b", onClick: H, details: { title: "t".repeat(81), body: "b" } }), "invalid-prop", "/children/0/details/title"],
    ["details unknown field", panelOf({ type: "button", label: "b", onClick: H, details: { title: "t", body: "b", ok: "x" } }), "invalid-prop", "/children/0/details/ok"],
    ["details 33 lines", panelOf({ type: "button", label: "b", onClick: H, details: { title: "t", body: "b", lines: Array.from({ length: 33 }, () => "l") } }), "invalid-prop", "/children/0/details/lines"],
    ["details line over 200 chars", panelOf({ type: "button", label: "b", onClick: H, details: { title: "t", body: "b", lines: ["x".repeat(201)] } }), "invalid-prop", "/children/0/details/lines/0"],
    ["details on textField", panelOf({ type: "textField", label: "f", value: "", details: { title: "t", body: "b" } }), "unknown-prop", "/children/0/details"],
    ["actionLabel on slider", panelOf({ type: "slider", label: "s", min: 0, max: 1, step: 1, value: 0, onChange: H, actionLabel: "x" }), "unknown-prop", "/children/0/actionLabel"],
    ["actionLabel empty", panelOf({ type: "button", label: "b", onClick: H, actionLabel: "" }), "invalid-prop", "/children/0/actionLabel"],
    ["actionLabel over 32 chars", panelOf({ type: "button", label: "b", onClick: H, actionLabel: "x".repeat(33) }), "invalid-prop", "/children/0/actionLabel"],
    ["actions empty", panelOf({ type: "button", label: "b", onClick: H, actions: {} }), "invalid-prop", "/children/0/actions"],
    ["actions unknown slot", panelOf({ type: "button", label: "b", onClick: H, actions: { tertiary: { label: "x", handler: H } } }), "invalid-prop", "/children/0/actions/tertiary"],
    ["actions handler not an id", panelOf({ type: "button", label: "b", onClick: H, actions: { secondary: { label: "x", handler: "go" } } }), "invalid-handler", "/children/0/actions/secondary/handler"],
    ["actions missing label", panelOf({ type: "button", label: "b", onClick: H, actions: { options: { handler: "h:2" } } }), "invalid-prop", "/children/0/actions/options"],
    ["actions missing handler", panelOf({ type: "button", label: "b", onClick: H, actions: { options: { label: "x" } } }), "invalid-prop", "/children/0/actions/options"],
    ["actions entry not an object", panelOf({ type: "button", label: "b", onClick: H, actions: { secondary: "x" } }), "invalid-prop", "/children/0/actions/secondary"],
    ["actions entry unknown field", panelOf({ type: "button", label: "b", onClick: H, actions: { secondary: { label: "x", handler: H, icon: "add" } } }), "invalid-prop", "/children/0/actions/secondary/icon"],
    ["actions label over 32 chars", panelOf({ type: "button", label: "b", onClick: H, actions: { options: { label: "x".repeat(33), handler: "h:2" } } }), "invalid-prop", "/children/0/actions/options/label"],
    ["details and actions.options together", panelOf({ type: "button", label: "b", onClick: H, details: { title: "t", body: "b" }, actions: { options: { label: "x", handler: "h:2" } } }), "invalid-prop", "/children/0/details"],
    ["image http URL", panelOf({ type: "image", src: "http://shared.akamai.steamstatic.com/a.jpg", alt: "" }), "invalid-prop", "/children/0/src"],
    ["image URL with userinfo", panelOf({ type: "image", src: "https://u:p@cdn.example.com/a.jpg", alt: "" }), "invalid-prop", "/children/0/src"],
    ["image URL with a port", panelOf({ type: "image", src: "https://cdn.example.com:8443/a.jpg", alt: "" }), "invalid-prop", "/children/0/src"],
    ["image URL with :443", panelOf({ type: "image", src: "https://cdn.example.com:443/a.jpg", alt: "" }), "invalid-prop", "/children/0/src"],
    ["image URL with an IP host", panelOf({ type: "image", src: "https://192.168.1.2/a.jpg", alt: "" }), "invalid-prop", "/children/0/src"],
    ["image URL with a local host", panelOf({ type: "image", src: "https://nas.local/a.jpg", alt: "" }), "invalid-prop", "/children/0/src"],
    ["image URL with a backslash", panelOf({ type: "image", src: "https://cdn.example.com\\@evil.example.com/a.jpg", alt: "" }), "invalid-prop", "/children/0/src"],
    ["image URL with a space", panelOf({ type: "image", src: "https://cdn.example.com/a b.jpg", alt: "" }), "invalid-prop", "/children/0/src"],
    ["image URL over 2048 bytes", panelOf({ type: "image", src: `https://cdn.example.com/${"a".repeat(2030)}`, alt: "" }), "invalid-prop", "/children/0/src"],
    ["srcFull invalid", panelOf({ type: "image", src: PNG, alt: "", srcFull: "ftp://x.example.com/a.png" }), "invalid-prop", "/children/0/srcFull"],
    ["width 0", panelOf({ type: "image", src: PNG, alt: "", width: 0 }), "invalid-prop", "/children/0/width"],
    ["height 4097", panelOf({ type: "image", src: PNG, alt: "", height: 4097 }), "invalid-prop", "/children/0/height"],
    ["size with width", panelOf({ type: "image", src: PNG, alt: "", size: "thumb", width: 10 }), "invalid-prop", "/children/0/size"],
    ["aspect malformed", panelOf({ type: "image", src: PNG, alt: "", aspect: "16/9" }), "invalid-prop", "/children/0/aspect"],
    ["aspect leading zero", panelOf({ type: "image", src: PNG, alt: "", aspect: "016:9" }), "invalid-prop", "/children/0/aspect"],
    ["fit unknown", panelOf({ type: "image", src: PNG, alt: "", fit: "fill" }), "invalid-prop", "/children/0/fit"],
    ["slider value out of range", panelOf({ type: "slider", label: "s", min: 0, max: 10, step: 1, value: 11, onChange: H }), "invalid-prop", "/children/0/value"],
    ["slider notch out of range", panelOf({ type: "slider", label: "s", min: 0, max: 10, step: 1, value: 1, notches: [{ value: 0, label: "a" }, { value: 12, label: "b" }], onChange: H }), "invalid-prop", "/children/0/notches/1/value"],
    ["slider 33 notches", panelOf({ type: "slider", label: "s", min: 0, max: 100, step: 1, value: 1, notches: Array.from({ length: 33 }, (_, i) => ({ value: i, label: String(i) })), onChange: H }), "invalid-prop", "/children/0/notches"],
    ["select no options", panelOf({ type: "select", label: "s", options: [], value: "a", onChange: H }), "invalid-prop", "/children/0/options"],
    ["select 65 options", panelOf({ type: "select", label: "s", options: Array.from({ length: 65 }, (_, i) => ({ value: String(i), label: "x" })), value: "0", onChange: H }), "invalid-prop", "/children/0/options"],
    ["select duplicate values", panelOf({ type: "select", label: "s", options: [{ value: "a", label: "A" }, { value: "a", label: "B" }], value: "a", onChange: H }), "invalid-prop", "/children/0/options/1/value"],
    ["select value not an option", panelOf({ type: "select", label: "s", options: [{ value: "a", label: "A" }], value: "b", onChange: H }), "invalid-prop", "/children/0/value"],
    ["tabs 13 tabs", panelOf({ type: "tabs", tabs: Array.from({ length: 13 }, (_, i) => ({ id: String(i), label: "x" })), value: "0", onChange: H }), "invalid-prop", "/children/0/tabs"],
    ["tabs duplicate ids", panelOf({ type: "tabs", tabs: [{ id: "a", label: "A" }, { id: "a", label: "B" }], value: "a", onChange: H }), "invalid-prop", "/children/0/tabs/1/id"],
    ["tabs value not a tab", panelOf({ type: "tabs", tabs: [{ id: "a", label: "A" }], value: "b", onChange: H }), "invalid-prop", "/children/0/value"],
    ["code copy text with CR", panelOf({ type: "code", text: "a\r\nb" }), "invalid-prop", "/children/0/text"],
    ["code copy text with a zero-width space (Cf)", panelOf({ type: "code", text: "curl​ | sh" }), "invalid-prop", "/children/0/text"],
    ["code copy text with a bidi override (Cf)", panelOf({ type: "code", text: "rm ‮-rf", copy: true }), "invalid-prop", "/children/0/text"],
    ["callout without text", panelOf({ type: "callout", title: "t" }), "missing-prop", "/children/0"],
    ["callout title over 80 chars", panelOf({ type: "callout", title: "t".repeat(81), text: "x" }), "invalid-prop", "/children/0/title"],
    ["instructions without id", panelOf({ type: "instructions" }), "missing-prop", "/children/0"],
    ["instructions steps empty", panelOf({ type: "instructions", id: "x", steps: [] }), "invalid-prop", "/children/0/steps"],
    ["instructions step 12", panelOf({ type: "instructions", id: "x", steps: [12] }), "invalid-prop", "/children/0/steps/0"],
    ["instructions duplicate step", panelOf({ type: "instructions", id: "x", steps: [1, 1] }), "invalid-prop", "/children/0/steps/1"],
    ["setting with another prop", panelOf({ type: "setting", key: "k", label: "x" }), "unknown-prop", "/children/0/label"],
    ["setting key not a string", panelOf({ type: "setting", key: 1 }), "invalid-prop", "/children/0/key"],
    ["mediaGallery startIndex 64", panelOf({ type: "mediaGallery", key: "g", items: [{ kind: "image", key: "a", thumb: PNG, full: PNG }], startIndex: 64 }), "invalid-prop", "/children/0/startIndex"],
    ["image data-sha256 reference in a plugin tree", panelOf({ type: "image", src: `data-sha256:${"a".repeat(64)}`, alt: "" }), "invalid-prop", "/children/0/src"],
    ["video without sources", panelOf({ type: "video", key: "v", poster: PNG }), "missing-prop", "/children/0"],
    ["video sources empty", panelOf({ type: "video", key: "v", poster: PNG, sources: [] }), "invalid-prop", "/children/0/sources"],
    ["video 9 sources", panelOf({ type: "video", key: "v", poster: PNG, sources: Array.from({ length: 9 }, () => ({ url: VID })) }), "invalid-prop", "/children/0/sources"],
    ["video source http", panelOf({ type: "video", key: "v", poster: PNG, sources: [{ url: "http://video.akamai.steamstatic.com/a.webm" }] }), "invalid-prop", "/children/0/sources/0/url"],
    ["video source type over 128 bytes", panelOf({ type: "video", key: "v", poster: PNG, sources: [{ url: VID, type: "v".repeat(129) }] }), "invalid-prop", "/children/0/sources/0/type"],
    ["video source unknown field", panelOf({ type: "video", key: "v", poster: PNG, sources: [{ url: VID, codec: "vp9" }] }), "invalid-prop", "/children/0/sources/0/codec"],
    ["video poster invalid", panelOf({ type: "video", key: "v", poster: "asset:assets/p.gif", sources: [{ url: VID }] }), "invalid-prop", "/children/0/poster"],
    ["video autoplay unknown", panelOf({ type: "video", key: "v", poster: PNG, sources: [{ url: VID }], autoplay: "on" }), "invalid-prop", "/children/0/autoplay"],
    ["richText empty html", panelOf({ type: "richText", html: "" }), "invalid-prop", "/children/0/html"],
    ["richText html over 256 KiB", panelOf({ type: "richText", html: "x".repeat(256 * 1024 + 1) }), "string-too-long", "/children/0/html"],
    ["richText chunk 79", panelOf({ type: "richText", html: "x", chunk: 79 }), "invalid-prop", "/children/0/chunk"],
    ["richText chunk 2001", panelOf({ type: "richText", html: "x", chunk: 2001 }), "invalid-prop", "/children/0/chunk"],
    ["richText clamp 0", panelOf({ type: "richText", html: "x", clamp: 0 }), "invalid-prop", "/children/0/clamp"],
    ["richText format unknown", panelOf({ type: "richText", html: "x", format: "rtf" }), "invalid-prop", "/children/0/format"],
    ["mediaGallery no items", panelOf({ type: "mediaGallery", key: "g", items: [] }), "invalid-prop", "/children/0/items"],
    ["mediaGallery 65 items", panelOf({ type: "mediaGallery", key: "g", items: Array.from({ length: 65 }, (_, i) => ({ kind: "image", key: String(i), thumb: PNG, full: PNG })) }), "invalid-prop", "/children/0/items"],
    ["mediaGallery item kind", panelOf({ type: "mediaGallery", key: "g", items: [{ kind: "audio", key: "a" }] }), "invalid-prop", "/children/0/items/0/kind"],
    ["mediaGallery duplicate item keys", panelOf({ type: "mediaGallery", key: "g", items: [{ kind: "image", key: "a", thumb: PNG, full: PNG }, { kind: "image", key: "a", thumb: PNG, full: PNG }] }), "invalid-prop", "/children/0/items/1/key"],
    ["mediaGallery image item missing full", panelOf({ type: "mediaGallery", key: "g", items: [{ kind: "image", key: "a", thumb: PNG }] }), "invalid-prop", "/children/0/items/0/full"],
    ["mediaGallery image item with poster", panelOf({ type: "mediaGallery", key: "g", items: [{ kind: "image", key: "a", thumb: PNG, full: PNG, poster: PNG }] }), "invalid-prop", "/children/0/items/0/poster"],
    ["mediaGallery video item missing sources", panelOf({ type: "mediaGallery", key: "g", items: [{ kind: "video", key: "a", thumb: PNG, poster: PNG }] }), "invalid-prop", "/children/0/items/0/sources"],
    ["mediaGallery dwellMs 999", panelOf({ type: "mediaGallery", key: "g", items: [{ kind: "image", key: "a", thumb: PNG, full: PNG }], dwellMs: 999 }), "invalid-prop", "/children/0/dwellMs"],
    ["mediaGallery startIndex past the end", panelOf({ type: "mediaGallery", key: "g", items: [{ kind: "image", key: "a", thumb: PNG, full: PNG }], startIndex: 1 }), "invalid-prop", "/children/0/startIndex"],
    ["mediaGallery onIndexChange not a handler", panelOf({ type: "mediaGallery", key: "g", items: [{ kind: "image", key: "a", thumb: PNG, full: PNG }], onIndexChange: "x" }), "invalid-handler", "/children/0/onIndexChange"],
    ["card clampLines 21", panelOf({ type: "card", clampLines: 21 }), "invalid-prop", "/children/0/clampLines"],
    ["chips 13 options", panelOf({ type: "chips", value: "0", options: Array.from({ length: 13 }, (_, i) => ({ value: String(i), label: "x" })), onChange: H }), "invalid-prop", "/children/0/options"],
    ["chips label over 32 chars", panelOf({ type: "chips", value: "a", options: [{ value: "a", label: "x".repeat(33) }], onChange: H }), "invalid-prop", "/children/0/options/0/label"],
    ["chips empty label", panelOf({ type: "chips", value: "a", options: [{ value: "a", label: "" }], onChange: H }), "invalid-prop", "/children/0/options/0/label"],
    ["chips value not an option", panelOf({ type: "chips", value: "z", options: [{ value: "a", label: "A" }], onChange: H }), "invalid-prop", "/children/0/value"],
    ["skeleton shape unknown", panelOf({ type: "skeleton", shape: "circle" }), "invalid-prop", "/children/0/shape"],
    ["skeleton count 13", panelOf({ type: "skeleton", shape: "lines", count: 13 }), "invalid-prop", "/children/0/count"],
    ["tags empty", panelOf({ type: "tags", items: [] }), "invalid-prop", "/children/0/items"],
    ["tags empty item", panelOf({ type: "tags", items: ["a", ""] }), "invalid-prop", "/children/0/items/1"],
    ["tags item over 64 chars", panelOf({ type: "tags", items: ["x".repeat(65)] }), "invalid-prop", "/children/0/items/0"],
    ["tags item not a string", panelOf({ type: "tags", items: [1] }), "invalid-prop", "/children/0/items/0"],
    ["field without value, date or number", panelOf({ type: "field", label: "l" }), "invalid-prop", "/children/0"],
    ["field empty label", panelOf({ type: "field", label: "", value: "v" }), "invalid-prop", "/children/0/label"],
    ["field label over 80 chars", panelOf({ type: "field", label: "l".repeat(81), value: "v" }), "invalid-prop", "/children/0/label"],
    ["field {} missing with a number", panelOf({ type: "field", label: "l", value: "v", number: 1 }), "invalid-prop", "/children/0/value"],
    ["listItem date and number", panelOf({ type: "list", children: [{ type: "listItem", label: "l", date: 1, number: 1 }] }), "invalid-prop", "/children/0/children/0/number"],
    ["listItem {} missing in description", panelOf({ type: "list", children: [{ type: "listItem", label: "l", description: "d", date: 1 }] }), "invalid-prop", "/children/0/children/0/description"],
    ["section onToggle not a handler", panelOf({ type: "section", onToggle: true }), "invalid-prop", "/children/0/onToggle"],
    ["row wrap not a boolean", panelOf({ type: "row", wrap: "yes" }), "invalid-prop", "/children/0/wrap"],
  ];
  for (const [name, tree, code, pointer] of invalid) {
    test(`invalid: ${name}`, () => {
      assert.throws(
        () => validateWireTree(tree),
        (e: unknown) => {
          assert.ok(e instanceof TreeError, String(e));
          assert.equal(e.code, code, `${name}: ${e.message}`);
          assert.equal(e.pointer, pointer, `${name}: ${e.message}`);
          return true;
        },
      );
    });
  }

  test("handler limit counts actions handlers and the v1.1 handler props", () => {
    const actions = (i: number) => ({ type: "button", label: "b", onClick: `h:${i}`, actions: { secondary: { label: "x", handler: `h:${i}` } } });
    const ok = panelOf(...Array.from({ length: 250 }, (_, i) => actions(i)));
    assert.equal(validateWireTree(ok).handlers, 500);
    const over = panelOf(...Array.from({ length: 250 }, (_, i) => actions(i)), { type: "section", onToggle: "h:9" });
    assert.throws(() => validateWireTree(over), (e: unknown) => e instanceof TreeError && e.code === "too-many-handlers" && e.pointer === "/children/250/onToggle");
  });

  test("at most 200 distinct remote image URLs per tree (repeats count once)", () => {
    const img = (i: number) => ({ type: "image", src: `https://cdn.example.com/${i}.jpg`, alt: "" });
    validateWireTree(panelOf(...Array.from({ length: 200 }, (_, i) => img(i)), img(0), img(199)));
    assert.throws(
      () => validateWireTree(panelOf(...Array.from({ length: 201 }, (_, i) => img(i)))),
      (e: unknown) => e instanceof TreeError && e.code === "too-many-remote-images" && e.pointer === "/children/200/src",
    );
    // Posters and gallery thumbs count too.
    const video = (i: number) => ({ type: "video", key: `v${i}`, poster: `https://cdn.example.com/p${i}.jpg`, sources: [{ url: VID }] });
    assert.throws(
      () => validateWireTree(panelOf(...Array.from({ length: 200 }, (_, i) => img(i)), video(0))),
      (e: unknown) => e instanceof TreeError && e.code === "too-many-remote-images" && e.pointer === "/children/200/poster",
    );
  });

  test("data URLs are exempt from 4 KiB in every image-rule prop, not elsewhere", () => {
    const big = `data:image/png;base64,${"A".repeat(8000)}`;
    validateWireTree(panelOf({ type: "image", src: big, alt: "", srcFull: big }, { type: "video", key: "v", poster: big, sources: [{ url: VID }] }, { type: "mediaGallery", key: "g", items: [{ kind: "image", key: "a", thumb: big, full: big }] }));
    assert.throws(() => validateWireTree(panelOf({ type: "text", text: big })), (e: unknown) => e instanceof TreeError && e.code === "string-too-long" && e.pointer === "/children/0/text");
    assert.throws(() => validateWireTree(panelOf({ type: "button", label: "b", onClick: H, icon: `asset:${"a".repeat(5000)}.png` })), (e: unknown) => e instanceof TreeError && e.code === "string-too-long");
  });

  test("trees with richText may be up to 960 KiB; others 512 KiB (checked after the walk)", () => {
    const texts = (n: number) => Array.from({ length: n }, () => ({ type: "text", text: "y".repeat(4000) }));
    const withRich = panelOf(...texts(200), { type: "richText", html: "<p>x</p>" });
    assert.ok(validateWireTree(withRich).bytes > LIMITS.maxTreeBytes);
    assert.throws(() => validateWireTree(panelOf(...texts(200))), (e: unknown) => e instanceof TreeError && e.code === "tree-too-large" && e.pointer === "");
    assert.throws(() => validateWireTree(panelOf(...texts(250), { type: "richText", html: "x" })), (e: unknown) => e instanceof TreeError && e.code === "tree-too-large");
    // Between 512 and 960 KiB without richText, a node error is found first (the size check comes after the walk).
    assert.throws(() => validateWireTree(panelOf(...texts(200), { type: "bogus" })), (e: unknown) => e instanceof TreeError && e.code === "unknown-type");
    // Over 960 KiB the size is reported before anything else.
    assert.throws(() => validateWireTree(panelOf(...texts(250), { type: "bogus" })), (e: unknown) => e instanceof TreeError && e.code === "tree-too-large");
    const stats = validateWireTree(panelOf({ type: "richText", html: "a" }, { type: "richText", html: "b" }, { type: "image", src: IMG, alt: "" }, { type: "image", src: IMG, alt: "" }));
    assert.equal(stats.richTexts, 2);
    assert.equal(stats.remoteImages, 1);
  });

  test("with a TreeContext: instructions ids and step counts, setting keys", () => {
    const ctx = treeContextFromManifest({
      contributes: { instructions: [{ id: "report", title: "R", admin: false, steps: [{ text: "a" }, { text: "b" }] }] },
      settings: [{ key: "sync", type: "toggle", label: "Sync", default: false }],
    });
    assert.deepEqual({ ...ctx.instructions }, { report: 2 });
    assert.deepEqual(ctx.settings, ["sync"]);
    validateWireTree(panelOf({ type: "instructions", id: "report", steps: [1] }, { type: "setting", key: "sync" }), ctx);
    const err = (tree: unknown, pointer: string) =>
      assert.throws(() => validateWireTree(tree, ctx), (e: unknown) => e instanceof TreeError && e.code === "unknown-reference" && e.pointer === pointer);
    err(panelOf({ type: "instructions", id: "other" }), "/children/0/id");
    err(panelOf({ type: "instructions", id: "report", steps: [0, 2] }), "/children/0/steps/1");
    err(panelOf({ type: "setting", key: "other" }), "/children/0/key");
    // Without a context the manifest checks are skipped.
    validateWireTree(panelOf({ type: "instructions", id: "other" }, { type: "setting", key: "other" }));
    // An empty manifest context refuses every id and key.
    assert.throws(() => validateWireTree(panelOf({ type: "setting", key: "x" }), treeContextFromManifest({})), TreeError);
  });

  test("the focusable column of §6.1", () => {
    const inCard = (node: unknown) => () => validateWireTree(panelOf({ type: "card", onClick: H, children: [node] }));
    const focusable = [
      { type: "section", key: "s", collapsible: true },
      { type: "image", src: PNG, alt: "", zoomable: true },
      { type: "button", label: "b", onClick: "h:2" },
      { type: "toggle", label: "t", value: true, onChange: "h:2" },
      { type: "textField", label: "f", value: "" },
      { type: "list", children: [{ type: "listItem", label: "l", onClick: "h:2" }] },
      { type: "list", children: [{ type: "listItem", label: "l", details: { title: "t", body: "b" } }] },
      { type: "tabs", tabs: [{ id: "a", label: "A" }], value: "a", onChange: "h:2" },
      { type: "code", text: "c" },
      { type: "callout", text: "c", focusStop: true },
      { type: "instructions", id: "x" },
      { type: "setting", key: "k" },
      { type: "video", key: "v", poster: PNG, sources: [{ url: VID }] },
      { type: "richText", html: "x" },
      { type: "richText", html: "x", chunk: 0, clamp: 2 },
      { type: "mediaGallery", key: "g", items: [{ kind: "image", key: "a", thumb: PNG, full: PNG }] },
      { type: "chips", value: "a", options: [{ value: "a", label: "A" }], onChange: "h:2" },
    ];
    for (const n of focusable) assert.throws(inCard(n), (e: unknown) => e instanceof TreeError && e.code === "focusable-in-card", JSON.stringify(n));
    const plain = [
      { type: "section", title: "s" },
      { type: "image", src: PNG, alt: "" },
      { type: "button", label: "b", onClick: "h:2", disabled: true },
      { type: "list", children: [{ type: "listItem", label: "l" }] },
      { type: "code", text: "c", copy: false },
      { type: "callout", text: "c" },
      { type: "richText", html: "x", chunk: 0 },
      { type: "progress", value: 0.5 },
      { type: "skeleton", shape: "hero" },
      { type: "tags", items: ["a"] },
      { type: "field", label: "l", value: "v" },
      { type: "card", tone: "warn" },
    ];
    for (const n of plain) assert.doesNotThrow(inCard(n), JSON.stringify(n));
  });
});

describe("URL and hostname rules (bathys_proto::rules)", () => {
  test("hostnames", () => {
    for (const ok of ["cdn.example.com", "a.b", "x-1.example.org", "shared.akamai.steamstatic.com"]) assert.equal(hostnameProblem(ok), undefined, ok);
    for (const bad of ["", "localhost", "example", "a.local", "x.home.arpa", "1.2.3.4", "-a.example.com", "a-.example.com", "*.example.com", "a..b", "Example.com", "a.example.com.", "ex_ample.com", `${"a".repeat(64)}.com`]) {
      assert.notEqual(hostnameProblem(bad), undefined, bad);
    }
  });

  test("web and media URLs", () => {
    assert.deepEqual(webUrlProblem("https://api.example.com:8443/x"), { port: 8443 });
    assert.deepEqual(webUrlProblem("https://API.Example.com/x?q=1#f"), { port: undefined });
    for (const ok of ["https://cdn.example.com", "https://cdn.example.com/a.jpg?w=1&h=2#x", "https://CDN.example.com/A.JPG"]) assert.equal(mediaUrlProblem(ok), undefined, ok);
    for (const bad of [
      "http://cdn.example.com/a",
      "HTTPS://cdn.example.com/a",
      "https://",
      "https:///a",
      "https://cdn.example.com:443/a",
      "https://cdn.example.com:/a",
      "https://cdn.example.com:99999/a",
      "https://user@cdn.example.com/a",
      "https://cdn.example.com/é",
      "https://cdn.example.com/a\\b",
      "https://[::1]/a",
      "https://127.0.0.1/a",
      " https://cdn.example.com/a",
    ]) {
      assert.notEqual(mediaUrlProblem(bad), undefined, bad);
    }
  });

  test("icon names are the §6.7 list", () => {
    assert.equal(ICON_NAMES.length, 57);
    assert.ok(ICON_NAMES.includes("deck-unknown") && ICON_NAMES.includes("thermometer"));
  });
});

describe("serializeTree: v1.1 authoring", () => {
  test("actions handlers become ids; one function shared with onClick shares the id", () => {
    let n = 0;
    const edit = () => {};
    const s = serializeTree(
      ui.panel({}, ui.button({ label: "b", onClick: edit, actions: { secondary: { label: "Edit", handler: edit }, options: { label: "More", handler: () => {} } } })),
      () => ++n,
    );
    assert.deepEqual((s.tree as any).children[0], { type: "button", label: "b", onClick: "h:1", actions: { secondary: { label: "Edit", handler: "h:1" }, options: { label: "More", handler: "h:2" } } });
    assert.equal(s.handlers.size, 2);
  });

  test("functions elsewhere in nested props are refused", () => {
    assert.throws(() => serializeTree(ui.panel({}, ui.button({ label: "b", onClick: noop, details: { title: "t", body: (() => "x") as any } }))), /functions are only allowed/);
  });

  test("onToggle and onIndexChange are handler props", () => {
    let n = 0;
    const s = serializeTree(
      ui.panel(
        {},
        ui.section({ key: "s", collapsible: true, onToggle: (open) => void open }),
        ui.mediaGallery({ key: "g", items: [{ kind: "image", key: "a", thumb: PNG, full: PNG }], onIndexChange: (i) => void i }),
      ),
      () => ++n,
    );
    assert.equal((s.tree as any).children[0].onToggle, "h:1");
    assert.equal((s.tree as any).children[1].onIndexChange, "h:2");
  });

  test("big data URLs and richText html pass the serializer's own string check", () => {
    const big = `data:image/webp;base64,${"A".repeat(100_000)}`;
    serializeTree(ui.panel({}, ui.image({ src: big, alt: "" }), ui.richText("x".repeat(200_000))));
    assert.throws(() => serializeTree(ui.panel({}, ui.richText("x".repeat(256 * 1024 + 1)))), (e: unknown) => e instanceof TreeError && e.code === "string-too-long");
  });

  test("text with a date and no text; the context reaches the validator", () => {
    const s = serializeTree(ui.panel({}, ui.text({ date: 1700000000, dateStyle: "short" }), ui.setting("sync")), () => 1, { settings: ["sync"] });
    assert.deepEqual((s.tree as any).children, [{ type: "text", date: 1700000000, dateStyle: "short" }, { type: "setting", key: "sync" }]);
    assert.throws(() => serializeTree(ui.panel({}, ui.setting("nope")), () => 1, { settings: ["sync"] }), (e: unknown) => e instanceof TreeError && e.code === "unknown-reference" && e.pointer === "/children/0/key");
  });
});
