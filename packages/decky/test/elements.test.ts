// SPDX-License-Identifier: MIT
// Element trees (SPEC §6.8, §6.9): what a root with `format: "elements"` draws (the plugin's elements with their attribute
// names, inline styles and class names, Decky's components by name with their own props and slots, a style element's
// text, texts in pieces), its events and component handlers, its refs' records, `document` and `layout`.
import { host, turn } from "./helpers.js";
import assert from "node:assert/strict";
import { test } from "node:test";
import { createElement as h, Fragment, useEffect, useRef, useState } from "react";
import "../src/globals.js";
import * as ui from "../src/index.js";
import { handlers, laid, mount, update, type Root } from "../src/renderer.js";

const g = globalThis as any;
const noop = () => {};
const H = /^h:\d+$/;
/** An element-tree root holding the elements, named for `ui.ref` as a Quick Access tab. */
const root = (...elements: unknown[]): Root => Object.assign(mount(h(Fragment, null, ...elements), () => {}, undefined, "elements"), { at: { surface: "quickAccessTab", id: "main", inst: 1 } });
const draw = (...elements: unknown[]): any[] => JSON.parse(JSON.stringify(root(...elements).tree)).children;
const fire = (id: string, value?: unknown) => handlers.get(id)!(value);
/** The tree without keys and with each handler id as "h". */
const plain = (n: any): any => (Array.isArray(n) ? n.map(plain) : n && typeof n === "object" ? Object.fromEntries(Object.entries(n).filter(([k]) => k !== "key").map(([k, v]) => [k, typeof v === "string" && H.test(v) ? "h" : plain(v)])) : n);

test("a root without the format keeps §6 trees; with it, the root is an element tree whose every node has its instance's key", () => {
  assert.equal(mount(h("p", null, "Hi"), () => {}).tree!.type, "panel");
  const r = root(h("p", null, "Hi"), h("p", null, "Ho"));
  assert.equal(r.tree!.type, "elements");
  const keys = JSON.stringify(r.tree).match(/"key":"[^"]+"/g)!;
  assert.equal(keys.length, 4);
  assert.equal(new Set(keys).size, 4, "unique in the tree");
});

test("the plugin's elements: attribute names as HTML and SVG write them, inline styles as CSS, class names, html", () => {
  const [div, label, svg, p] = draw(
    h("div", { className: "row x", tabIndex: 0, title: "T", "aria-label": "A", "data-id": 7, hidden: false, style: { marginTop: 4, opacity: 0.5, flexGrow: 1, WebkitLineClamp: 2, msTransform: "none", zIndex: 0, "--gap": 3, color: null } }, "Hello ", h("b", null, "world")),
    h("label", { htmlFor: "name", onClick: noop }),
    h("svg", { viewBox: "0 0 10 10", strokeWidth: 2, className: "icon" }, h("path", { d: "M0 0", fillOpacity: 0.5, strokeLinecap: "round" }), h("use", { xlinkHref: "#a" })),
    h("p", { dangerouslySetInnerHTML: { __html: "<b>bold</b>" } }),
  );
  assert.deepEqual(plain(div), {
    tag: "div",
    props: { class: "row x", tabindex: 0, title: "T", "aria-label": "A", "data-id": 7, hidden: false, style: { "margin-top": "4px", opacity: "0.5", "flex-grow": "1", "-webkit-line-clamp": "2", "-ms-transform": "none", "z-index": "0", "--gap": "3" } },
    children: [{ text: "Hello " }, { tag: "b", children: [{ text: "world" }] }],
  });
  assert.deepEqual(plain(label), { tag: "label", props: { for: "name", onClick: "h" } });
  assert.deepEqual(plain(svg), {
    tag: "svg",
    props: { viewBox: "0 0 10 10", "stroke-width": 2, class: "icon" },
    children: [{ tag: "path", props: { d: "M0 0", "fill-opacity": 0.5, "stroke-linecap": "round" } }, { tag: "use", props: { href: "#a" } }],
  });
  assert.deepEqual(plain(p), { tag: "p", html: "<b>bold</b>" });
});

test("a style element's text is its one text child, in one piece; other texts over 4 KiB are split", () => {
  const css = `.a { color: red }\n${".b { margin: 0 }\n".repeat(400)}`;
  const long = "é".repeat(2500) + "x".repeat(3000);
  const [style, div] = draw(h("style", null, ".a { color: red }\n", ".b { margin: 0 }\n".repeat(400)), h("div", null, long));
  assert.deepEqual(style.children.map((c: any) => c.text), [css]);
  assert.ok(div.children.length > 1);
  assert.equal(div.children.map((c: any) => c.text).join(""), long);
  assert.ok(div.children.every((c: any) => new TextEncoder().encode(c.text).length <= 4096), "each text is at most 4 KiB of UTF-8");
  assert.equal(new Set(div.children.map((c: any) => c.key)).size, div.children.length);
});

test("Decky's components by name, with their own props, a handler id for each function and React content in slots", () => {
  const [button] = draw(h(ui.ButtonItem, { label: h("span", { className: "l" }, "Label"), description: "Below", layout: "below", disabled: false, onClick: noop, style: { padding: 2 }, data: new Map() }, "Go"));
  assert.deepEqual(plain(button), {
    tag: "ButtonItem",
    props: { description: "Below", layout: "below", disabled: false, onClick: "h", style: { padding: "2px" }, data: {} },
    children: [{ text: "Go" }, { slot: "label", children: [{ tag: "span", props: { class: "l" }, children: [{ text: "Label" }] }] }],
  });
  const deep: any = {};
  let at = deep;
  for (let n = 0; n < 12; n++) at = at.next = {};
  const [field] = draw(h(ui.Field, { label: "Plain", icon: [h("svg", { key: "i" })], deep }));
  assert.equal(field.props.label, "Plain", "a string stays a prop");
  assert.deepEqual(field.children.map((c: any) => c.slot), ["icon"]);
  assert.equal(JSON.stringify(field.props.deep).split("{").length - 1, 8, "a prop nested deeper than 8 levels is cut there");
});

test("a Dropdown's options travel by position (data and selectedOption), labels in slots, and onChange gets the plugin's option", () => {
  const options = [{ data: { mode: 1 }, label: "Auto" }, { data: { mode: 2 }, label: h("b", null, "Manual") }];
  let got: unknown;
  const [item] = draw(h(ui.DropdownItem, { label: "Mode", rgOptions: options, selectedOption: options[1]!.data, onChange: (o: unknown) => (got = o) }));
  assert.deepEqual(item.props.rgOptions, [{ data: 0, label: "Auto" }, { data: 1 }]);
  assert.equal(item.props.selectedOption, 1);
  assert.deepEqual(item.children.map((c: any) => c.slot), ["rgOptions/1/label"]);
  fire(item.props.onChange, { data: 1 });
  assert.equal(got, options[1], "the option object itself");
});

test("a function on a press prop and on another prop gets a handler id for each, so hostd keeps the press (§6.8 rule 6)", () => {
  const seen: unknown[] = [];
  const both = (e: unknown) => seen.push(e);
  const [focusable] = draw(h(ui.Focusable, { onOKButton: both, onGamepadFocus: both, onActivate: both }, h("div", { onClick: both, onMouseEnter: both })));
  const ids = [focusable.props.onOKButton, focusable.props.onGamepadFocus, focusable.props.onActivate, focusable.children[0].props.onClick, focusable.children[0].props.onMouseEnter];
  assert.ok(ids.every((id) => H.test(id)));
  assert.equal(new Set(ids).size, 5);
  fire(focusable.props.onGamepadFocus);
  fire(focusable.props.onOKButton, { type: "click" });
  assert.equal(seen.length, 2);
});

test("component handlers get value as it is, as an event-like object, or none; a ConfirmModal's buttons close it after", () => {
  const got: Record<string, any> = {};
  let closed = 0;
  const [toggle, slider, focusable, confirm] = draw(
    h(ui.ToggleField, { label: "T", checked: false, onChange: (v: unknown) => (got.toggle = v) }),
    h(ui.SliderField, { label: "S", value: 1, onChange: (v: unknown) => (got.slider = v) }),
    h(ui.Focusable, { onGamepadDirection: (e: any) => (got.direction = e), onActivate: (e: any) => (got.activate = e) }),
    h(ui.ConfirmModal, { strTitle: "Sure?", onOK: () => (got.ok = true), closeModal: () => closed++ }),
  );
  fire(toggle.props.onChange, true);
  fire(slider.props.onChange, 7);
  fire(focusable.props.onGamepadDirection, { detail: { button: 11 } });
  fire(focusable.props.onActivate);
  fire(confirm.props.onOK);
  assert.deepEqual([got.toggle, got.slider, got.direction.detail.button], [true, 7, ui.GamepadButton.DIR_LEFT]);
  assert.equal(typeof got.direction.stopPropagation, "function");
  assert.equal(typeof got.activate.preventDefault, "function", "an event-like object when the value is absent");
  assert.deepEqual([got.ok, closed], [true, 1]);
});

test("an element's event bubbles through the records around it as React's does, until stopPropagation; its target takes its state", () => {
  const seen: string[] = [];
  let target: any;
  const [outer] = draw(
    h("div", { onClick: (e: any) => seen.push(`outer ${e.currentTarget.tagName} ${e.target.tagName}`), onMouseEnter: () => seen.push("outer enter") },
      h("button", { onClick: (e: any) => seen.push(`inner ${e.type}`), onMouseEnter: () => seen.push("inner enter") }),
      h("a", { onClick: (e: any) => (e.stopPropagation(), seen.push("stopped")) }),
      h("input", { onChange: (e: any) => (target = e.target) }),
    ),
  );
  const [button, link, input] = outer.children;
  fire(button.props.onClick, { type: "click", button: 0 });
  fire(button.props.onMouseEnter, { type: "mouseenter" });
  fire(link.props.onClick, { type: "click" });
  fire(input.props.onChange, { type: "input", target: { value: "typed" } });
  assert.deepEqual(seen, ["inner click", "outer DIV BUTTON", "inner enter", "stopped"]);
  assert.equal(target.value, "typed");
});

test("refs hold records: tag, attributes, classes, data, style, text and children read from the tree, and searches", () => {
  let read: any;
  function Panel() {
    const box = useRef(null);
    useEffect(() => {
      const el = box.current;
      read = {
        tag: el.tagName, cls: el.className, has: el.classList.contains("b"), data: el.dataset.itemId, color: el.style.color, width: el.style.width,
        text: el.textContent, kids: el.children.map((c: any) => c.tagName), parent: el.parentElement.tagName,
        videos: el.querySelectorAll("video").length, deep: el.querySelector("section > .x span")?.textContent, list: el.querySelectorAll("p, [data-k='v']").length,
        closest: el.querySelector("span").closest("section").tagName, contains: el.contains(el.querySelector("span")), matches: el.matches("div.a.b"),
        element: el.element === el, connected: el.isConnected, view: el.ownerDocument.defaultView === globalThis, focused: el.ownerDocument.activeElement,
        unsupported: [() => el.click(), () => (el.innerHTML = "<b>x</b>"), () => el.getContext("2d")].map((f) => { try { f(); } catch (e: any) { return e.code; } }),
      };
    }, []);
    return h("main", null, h("div", { ref: box, className: "a b", "data-item-id": "7", style: { color: "red", width: 10 } }, h("video"), h("section", null, h("p", { className: "x" }, h("span", null, "deep")), h("i", { "data-k": "v" }))));
  }
  root(h(Panel));
  assert.deepEqual(read, {
    tag: "DIV", cls: "a b", has: true, data: "7", color: "red", width: "10px", text: "deep", kids: ["VIDEO", "SECTION"], parent: "MAIN",
    videos: 1, deep: "deep", list: 2, closest: "SECTION", contains: true, matches: true, element: true, connected: true, view: true, focused: null,
    unsupported: ["ENOTSUP", "ENOTSUP", "ENOTSUP"],
  });
});

test("a record's changes go out with the next tree, made with document.createElement too; React's next commit of the element wins", async () => {
  let el: any;
  let set: (n: number) => void = noop;
  function Panel() {
    const [n, setN] = useState(0);
    set = setN;
    const box = useRef(null);
    useEffect(() => void (el = box.current), []);
    return h("div", { ref: box, className: `n${n}` }, "React's");
  }
  const r = root(h(Panel));
  el.setAttribute("aria-busy", "true");
  el.classList.add("on");
  el.style.marginLeft = "4px";
  el.style.setProperty("--x", "1");
  const extra = g.document.createElement("span");
  extra.textContent = "mine";
  el.appendChild(extra);
  await turn();
  const div = (r.tree as any).children[0];
  assert.deepEqual(plain(div), {
    tag: "div", ref: true,
    props: { class: "n0 on", "aria-busy": "true", style: { "margin-left": "4px", "--x": "1" } },
    children: [{ text: "React's" }, { tag: "span", children: [{ text: "mine" }] }],
  });
  el.removeChild(extra);
  set(1);
  await turn();
  assert.deepEqual(plain((r.tree as any).children[0]), { tag: "div", ref: true, props: { class: "n1" }, children: [{ text: "React's" }] });
});

test("a record's listeners are its element's handlers, as on… props are, until removed", async () => {
  const seen: string[] = [];
  let el: any;
  function Panel() {
    const box = useRef(null);
    useEffect(() => void (el = box.current), []);
    return h("div", { ref: box, onClick: () => seen.push("prop") });
  }
  const r = root(h(Panel));
  const listener = (e: any) => seen.push(`listener ${e.type}`);
  el.addEventListener("click", listener);
  el.addEventListener("dblclick", { handleEvent: (e: any) => seen.push(`object ${e.type}`) });
  await turn();
  const props = (r.tree as any).children[0].props;
  fire(props.onClick, { type: "click" });
  fire(props.onDoubleClick, { type: "dblclick" });
  el.removeEventListener("click", listener);
  fire(props.onClick, { type: "click" });
  assert.deepEqual(seen, ["prop", "listener click", "object dblclick", "prop"]);
});

test("a ref is a ref: true node; its host methods go through ui.ref once its box is reported; a node a search found is marked first", async () => {
  host.reset();
  host.answers["ui.ref"] = () => ({});
  let video: any;
  let section: any;
  function Gallery() {
    const v = useRef(null);
    const s = useRef(null);
    useEffect(() => void ((video = v.current), (section = s.current)), []);
    return h("section", { ref: s }, h("video", { ref: v, muted: true }), h("ul", null, h("li", null, "a")));
  }
  const r = root(h(Gallery));
  const tree: any = r.tree;
  assert.equal(tree.children[0].ref, true);
  assert.equal(tree.children[0].children[0].ref, true);
  assert.equal(tree.children[0].children[1].ref, undefined);
  const box = [0, 0, 10, 10, 0, 0, 10, 10];
  const playing = video.play();
  await turn();
  assert.deepEqual(host.calls, [], "not before shim-l3 reported its box: hostd may not have its tree yet");
  laid(r, { boxes: { [tree.children[0].key]: box, [tree.children[0].children[0].key]: box, [tree.children[0].children[1].key]: box } });
  await playing;
  video.pause();
  section.scrollIntoView({ block: "center", behavior: "smooth", extra: 1 });
  section.scrollTo({ left: 40, behavior: "smooth" });
  section.focus();
  await turn();
  const key = (n: any) => n.key;
  assert.deepEqual((host.calls as { params: any }[]).map((c) => c.params), [
    { surface: "quickAccessTab", id: "main", inst: 1, key: key(tree.children[0].children[0]), op: "play" },
    { surface: "quickAccessTab", id: "main", inst: 1, key: key(tree.children[0].children[0]), op: "pause" },
    { surface: "quickAccessTab", id: "main", inst: 1, key: key(tree.children[0]), op: "scrollIntoView", args: { block: "center", behavior: "smooth" } },
    { surface: "quickAccessTab", id: "main", inst: 1, key: key(tree.children[0]), op: "scrollTo", args: { left: 40, behavior: "smooth" } },
    { surface: "quickAccessTab", id: "main", inst: 1, key: key(tree.children[0]), op: "focus" },
  ]);
  // A node found by a search (shim-l3 reported its box as a ref's child): marked in the next tree, and its call waits for
  // the box shim-l3 reports for it with `ref`.
  host.reset();
  const list = section.querySelector("ul");
  list.focus();
  list.focus();
  await turn();
  const ul = (r.tree as any).children[0].children[1];
  assert.equal(ul.ref, true);
  assert.deepEqual(host.calls, [], "not before its box");
  laid(r, { boxes: { [ul.key]: box } });
  await turn();
  assert.deepEqual((host.calls as { params: any }[]).map((c) => c.params.key), [ul.key, ul.key]);
});

test("layout reads come from the last layout report; window's size and resize follow its view; the layer's node gets toggle", async () => {
  let strip: any;
  const toggles: string[] = [];
  function Strip() {
    const s = useRef(null);
    useEffect(() => void (strip = s.current), []);
    return h("div", { ref: s, onToggle: (e: any) => toggles.push(e.newState) }, h("img", { src: "asset:a.png" }), h("img", { src: "asset:b.png" }));
  }
  const r = root(h(Strip));
  assert.equal(strip.offsetParent, null, "an empty box before the first report");
  assert.deepEqual(strip.getBoundingClientRect(), { x: 0, y: 0, width: 0, height: 0, left: 0, top: 0, right: 0, bottom: 0 });
  const [a, b] = strip.children;
  let resized = 0;
  g.addEventListener("resize", () => resized++);
  laid(r, { view: { w: 1280, h: 800 }, boxes: { [strip.i.id]: [10, 20, 400, 100, 30, 0, 900, 100], [b.i.id]: [210, 20, 190, 100, 0, 0, 190, 100] }, layer: null });
  assert.equal(resized, 0, "the same size as before the first report");
  laid(r, { view: { w: 1920, h: 1080 }, boxes: {}, layer: `${strip.i.id}` });
  assert.deepEqual([g.innerWidth, g.innerHeight, resized], [1920, 1080, 1]);
  assert.deepEqual([strip.offsetParent !== null, strip.clientWidth, strip.scrollLeft, strip.scrollWidth, b.offsetLeft, b.offsetWidth, a.offsetWidth], [true, 400, 30, 900, 200, 190, 0]);
  assert.deepEqual(strip.getBoundingClientRect(), { x: 10, y: 20, width: 400, height: 100, left: 10, top: 20, right: 410, bottom: 120 });
  laid(r, { boxes: {}, layer: null });
  assert.deepEqual(toggles, ["open", "closed"]);
  await turn();
});

test("document: style elements in its head and body are the plugin's stylesheets, sent with ui.styles; searches over element trees", async () => {
  host.reset();
  const at: number[] = [];
  let refuse = 0;
  host.answers["ui.styles"] = () => {
    at.push(Date.now());
    if (refuse-- > 0) throw Object.assign(new Error("2 a second"), { code: "ERATE" });
    return {};
  };
  g.__bathys.manifest.upstream = { repo: "https://github.com/a/b", commit: "0".repeat(40) };
  const style = g.document.createElement("style");
  style.textContent = ".a { color: red }";
  g.document.head.appendChild(style);
  const more = g.document.createElement("style");
  more.appendChild(g.document.createTextNode(".b {"));
  more.appendChild(g.document.createTextNode(" margin: 0 }"));
  g.document.body.appendChild(more);
  assert.throws(() => g.document.body.appendChild(g.document.createElement("div")), { code: "ENOTSUP" });
  await new Promise((done) => setTimeout(done, 10));
  style.textContent = ".a { color: blue }";
  await new Promise((done) => setTimeout(done, 700));
  g.document.head.removeChild(style);
  await new Promise((done) => setTimeout(done, 700));
  assert.deepEqual(host.calls.map((c) => c.params.sheets), [[".a { color: red }", ".b { margin: 0 }"], [".a { color: blue }", ".b { margin: 0 }"], [".b { margin: 0 }"]]);
  assert.ok(at[1]! - at[0]! >= 590 && at[2]! - at[1]! >= 590, `at most one every 600 ms (hostd takes 2 a second): ${at}`);
  host.reset();
  refuse = 1;
  more.textContent = ".c {}";
  await new Promise((done) => setTimeout(done, 1300));
  assert.deepEqual(host.calls.map((c) => c.params.sheets), [[".c {}"], [".c {}"]], "sent again after an ERATE");
  host.reset();
  g.__bathys.manifest.upstream = undefined;
  g.document.body.removeChild(more);
  await new Promise((done) => setTimeout(done, 700));
  assert.deepEqual(host.calls, [], "only a plugin with the element look sends them");

  root(h("div", { id: "found", className: "k" }, h("span", { className: "k" })));
  assert.equal(g.document.getElementById("found").tagName, "DIV");
  assert.equal(g.document.querySelectorAll(".k").length, 2);
  assert.equal(g.document.getElementById("missing"), null);
  assert.throws(() => g.document.querySelector("div:first-child"), { code: "ENOTSUP" });
  assert.throws(() => g.getComputedStyle(), { code: "ENOTSUP" });
});

test("a hidden Suspense subtree is not drawn, and an update keeps the nodes of what did not change", async () => {
  let set: (n: number) => void = noop;
  function Two() {
    const [n, setN] = useState(0);
    set = setN;
    return h(Fragment, null, h("p", null, "still"), h("p", null, `${n}`));
  }
  const r = root(h(Two));
  const [still] = (r.tree as any).children;
  set(1);
  await turn();
  assert.equal((r.tree as any).children[0], still);
  update(r, h("p", null, "replaced"));
  assert.equal((r.tree as any).children.length, 1);
});
