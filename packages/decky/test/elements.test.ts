// SPDX-License-Identifier: MIT
// Element trees (SPEC §6.8, §6.9): what a root with `format: "elements"` draws (the plugin's elements with their attribute
// names, inline styles and class names, Decky's components by name with their own props and slots, a style element's
// text, texts in pieces), its events and component handlers, its refs' records, `document` and `layout`.
import { host, turn } from "./helpers.js";
import assert from "node:assert/strict";
import { mock, test } from "node:test";
import { createElement as h, Fragment, useEffect, useRef, useState } from "react";
import "../src/globals.js";
import * as ui from "../src/index.js";
import { readFileSync } from "node:fs";
import { elementRoots, handlers, laid, mount, NODE_PROPS, unmount, update, type Root } from "../src/renderer.js";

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

test("the plugin's elements: attribute names and boolean values as React DOM writes them, inline styles as CSS, class names, html", () => {
  const warned: string[] = [];
  const warn = console.warn;
  console.warn = (m: string) => void warned.push(m);
  const [div, label, svg, p, input, long, style, img] = draw(
    h("div", { className: "row x", tabIndex: 0, title: "T", "aria-label": "A", "data-id": 7, hidden: true, inert: false, "aria-hidden": true, draggable: false, "data-on": true, style: { marginTop: 4, opacity: 0.5, flexGrow: 1, WebkitLineClamp: 2, msTransform: "none", zIndex: 0, "--gap": 3, color: null } }, "Hello ", h("b", null, "world")),
    h("label", { htmlFor: "name", onClick: noop }),
    h("svg", { viewBox: "0 0 10 10", strokeWidth: 2, className: "icon", tabIndex: -1, "data-iconName": "i", "aria-hidden": true }, h("path", { d: "M0 0", fillOpacity: 0.5, strokeLinecap: "round" }), h("use", { xlinkHref: "#a" })),
    h("p", { dangerouslySetInnerHTML: { __html: "<b>bold</b>" } }),
    h("input", { defaultValue: "seed", defaultChecked: true, disabled: false }),
    h("p", { dangerouslySetInnerHTML: { __html: `<p>${"é".repeat(150_000)}</p>` } }),
    h("style", { dangerouslySetInnerHTML: { __html: ".z { margin: 0 }" } }),
    h("img", { title: "t".repeat(5000), src: `data:image/png;base64,${"A".repeat(6000)}` }),
  );
  console.warn = warn;
  assert.deepEqual(plain(div), {
    tag: "div",
    props: { class: "row x", tabindex: 0, title: "T", "aria-label": "A", "data-id": 7, hidden: "", "aria-hidden": "true", draggable: "false", "data-on": "true", style: { "margin-top": "4px", opacity: "0.5", "flex-grow": "1", "-webkit-line-clamp": "2", "-ms-transform": "none", "z-index": "0", "--gap": "3" } },
    children: [{ text: "Hello " }, { tag: "b", children: [{ text: "world" }] }],
  });
  assert.deepEqual(plain(label), { tag: "label", props: { for: "name", onClick: "h" } });
  assert.deepEqual(plain(svg), {
    tag: "svg",
    props: { viewBox: "0 0 10 10", "stroke-width": 2, class: "icon", tabindex: -1, "data-iconname": "i", "aria-hidden": "true" },
    children: [{ tag: "path", props: { d: "M0 0", "fill-opacity": 0.5, "stroke-linecap": "round" } }, { tag: "use", props: { href: "#a" } }],
  });
  assert.deepEqual(plain(p), { tag: "p", html: "<b>bold</b>" });
  assert.deepEqual(plain(input), { tag: "input", props: { value: "seed", checked: "" } }, "React's defaultValue and defaultChecked set value and checked");
  const bytes = new TextEncoder().encode(long.html).length;
  assert.ok(bytes <= 256 << 10 && bytes > (256 << 10) - 4, "html: its first 256 KiB, cut between characters");
  assert.deepEqual(plain(style), { tag: "style", children: [{ text: ".z { margin: 0 }" }] }, "a style element's dangerouslySetInnerHTML is its text");
  assert.equal(img.props.title, "t".repeat(4096), "an attribute over 4 KiB is cut to it");
  assert.equal(img.props.src.length, 6022, "a data: URL is not cut (image.src takes 256 KiB)");
  assert.deepEqual(warned, ["img title: cut to 4 KiB for its element tree (§6.8 rule 3)"]);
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
  const long = "é".repeat(3000);
  const [item] = draw(h(ui.Field, { label: "Short", description: long }));
  assert.equal(item.props.description, undefined);
  const [slot] = item.children;
  assert.equal(slot.slot, "description", "a string over 4 KiB goes in a slot, as text in pieces");
  assert.equal(slot.children.map((t: any) => t.text).join(""), long);
  assert.ok(slot.children.length > 1);
});

test("a string over 4 KiB in a component prop of another kind than node is cut, as no slot holds it, and logged once", async () => {
  const warn = mock.method(console, "warn", noop);
  try {
    const long = "é".repeat(3000);
    let set: (n: number) => void = noop;
    function Form() {
      const [n, setN] = useState(0);
      set = setN;
      return h(Fragment, null, h(ui.TextField, { label: long, value: long + n, tooltip: long, placeholder: "short" }), h(ui.Tabs, { tabs: [{ id: long, title: long, content: "c" }] }));
    }
    const r = root(h(Form));
    set(1);
    await turn();
    const [field, tabs] = (r.tree as any).children;
    assert.deepEqual(field.children.map((c: any) => c.slot), ["label"], "label is a node prop");
    assert.equal(field.props.value, "é".repeat(2048));
    assert.equal(field.props.tooltip, "é".repeat(2048));
    assert.equal(field.props.placeholder, "short");
    assert.equal(tabs.props.tabs[0].id, "é".repeat(2048), "a list field of another kind is cut too");
    assert.equal(tabs.props.tabs[0].title, undefined);
    assert.deepEqual(tabs.children.map((c: any) => c.slot), ["tabs/0/title"]);
    assert.deepEqual(warn.mock.calls.map((c) => c.arguments[0]), ["TextField value: cut to 4 KiB for its element tree (§6.8 rule 3)", "TextField tooltip: cut to 4 KiB for its element tree (§6.8 rule 3)", "Tabs tabs/0/id: cut to 4 KiB for its element tree (§6.8 rule 3)"], "once per element and prop, not on every render");
  } finally {
    warn.mock.restore();
  }
});

test("the components' node props are element-components.json's", () => {
  const json = JSON.parse(readFileSync(new URL("../../../crates/bathys-proto/element-components.json", import.meta.url), "utf8"));
  const nodes = (v: unknown, path: string): string[] =>
    v === "node" ? [path] : Array.isArray(v) ? v.flatMap((x) => nodes(x, path)) : v && typeof v === "object" ? Object.entries(v).flatMap(([k, x]) => nodes(x, path ? `${path}/${k}` : k)) : [];
  const want = Object.fromEntries(Object.entries(json).map(([c, p]) => [c, [...new Set(nodes(p, ""))].sort().join(" ")]).filter(([, p]) => p));
  assert.deepEqual(NODE_PROPS, want);
});

test("a slot appearing remounts none of a component's children", async () => {
  let bump = noop;
  function Counter() {
    const [n, setN] = useState(0);
    useEffect(() => void (bump = () => setN((x: number) => x + 1)), []);
    return h("span", null, `${n}`);
  }
  const row = (label: unknown) => h(ui.Field, { label }, [h(Counter, { key: "c" })]);
  const r = root(row("Plain"));
  bump();
  await turn();
  update(r, h(Fragment, null, row(h("b", null, "Bold"))));
  const field = (r.tree as any).children[0];
  assert.deepEqual(field.children.map((c: any) => c.slot ?? c.tag), ["span", "label"]);
  assert.equal(field.children[0].children[0].text, "1", "the counter kept its state");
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
  // A ConfirmModal without onOK or onCancel: every button it shows still closes it.
  const [bare] = draw(h(ui.ConfirmModal, { strTitle: "Delete?", strMiddleButtonText: "Later", closeModal: () => closed++ }));
  for (const k of ["onOK", "onCancel", "onMiddleButton"]) fire(bare.props[k]);
  assert.equal(closed, 4);
  assert.equal(draw(h(ui.ConfirmModal, { strTitle: "Sure?" }))[0].props.onMiddleButton, undefined, "no middle button, no handler");
});

test("a MenuItem's press runs its onSelected, then closes its menu, also with no onSelected or one that throws", () => {
  const got: string[] = [];
  let closed = 0;
  const r = Object.assign(root(h(ui.MenuItem, { onSelected: () => got.push("a") }, "A"), h(ui.MenuItem, null, "B"), h(ui.MenuItem, { onSelected: () => { throw new Error("C"); } }, "C")), { menu: () => closed++ });
  const [a, b, c] = JSON.parse(JSON.stringify(r.tree)).children;
  fire(a.props.onSelected);
  fire(b.props.onSelected);
  assert.throws(() => fire(c.props.onSelected), /C/);
  assert.deepEqual([got, closed], [["a"], 3]);
});

test("an element's event bubbles through the records around it as React's does, until stopPropagation; its target takes its state", () => {
  const seen: string[] = [];
  let target: any;
  const [outer] = draw(
    h("div", { onClick: (e: any) => seen.push(`outer ${e.currentTarget.tagName} ${e.target.tagName}`), onMouseEnter: () => seen.push("outer enter") },
      h("button", { onClick: (e: any) => seen.push(`inner ${e.type}`), onMouseEnter: () => seen.push("inner enter") }),
      h("a", { onClick: (e: any) => (e.stopPropagation(), seen.push("stopped")) }),
      h("input", { defaultValue: "seed", onChange: (e: any) => (target = e.target), onFocus: (e: any) => (target = e.target) }),
      h("video", { onPause: (e: any) => (target = e.target) }),
    ),
  );
  const [button, link, input, video] = outer.children;
  fire(button.props.onClick, { type: "click", button: 0 });
  fire(button.props.onMouseEnter, { type: "mouseenter" });
  fire(link.props.onClick, { type: "click" });
  fire(input.props.onFocus, { type: "focus" });
  assert.equal(target.value, "seed", "an uncontrolled input reads its value attribute until typed into");
  fire(input.props.onChange, { type: "input", target: { value: "typed" } });
  assert.deepEqual(seen, ["inner click", "outer DIV BUTTON", "inner enter", "stopped"]);
  assert.equal(target.value, "typed");
  fire(video.props.onPause, { type: "pause", paused: true, currentTime: 3 });
  assert.deepEqual([target.paused, target.currentTime], [true, 3]);
});

test("a component's DOM event bubbles through the nodes around it as an element's does, until stopPropagation", () => {
  const seen: string[] = [];
  const [outer] = draw(
    h("div", { onClick: (e: any) => seen.push(`outer ${e.type}`) },
      h(ui.DialogButton, { onClick: (e: any) => seen.push(`button ${e.type}`) }, "Go"),
      h(ui.Focusable, { onClick: (e: any) => (e.stopPropagation(), seen.push("stopped")) }, "Stop"),
      h(ui.DialogButton, { onClick: (e: any) => seen.push(`pressed ${e.detail?.button}`) }, "A"),
    ),
  );
  const [button, stop, pressed] = outer.children;
  fire(button.props.onClick, { type: "click" });
  fire(stop.props.onClick, { type: "click" });
  // a gamepad press is no DOM event: it reaches the button only
  fire(pressed.props.onClick, { detail: { button: 1 } });
  assert.deepEqual(seen, ["button click", "outer click", "stopped", "pressed 1"]);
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
        stops: el.querySelectorAll('[tabindex]:not([tabindex="-1"])').map((n: any) => n.tagName),
        svg: [el.querySelector("svg").getAttribute("viewBox"), el.querySelector("svg").getAttribute("stroke-width"), el.querySelector("svg").getAttribute("strokewidth")],
      };
    }, []);
    return h("main", null, h("div", { ref: box, className: "a b", "data-item-id": "7", style: { color: "red", width: 10 } }, h("video", { tabIndex: 0 }), h("section", { tabIndex: -1 }, h("p", { className: "x" }, h("span", null, "deep")), h("i", { "data-k": "v" })), h("svg", { viewBox: "0 0 1 1", strokeWidth: 2 })));
  }
  root(h(Panel));
  assert.deepEqual(read, {
    tag: "DIV", cls: "a b", has: true, data: "7", color: "red", width: "10px", text: "deep", kids: ["VIDEO", "SECTION", "SVG"], parent: "MAIN",
    videos: 1, deep: "deep", list: 2, closest: "SECTION", contains: true, matches: true, element: true, connected: true, view: true, focused: null,
    unsupported: ["ENOTSUP", "ENOTSUP", "ENOTSUP"], stops: ["VIDEO"], svg: ["0 0 1 1", "2", null],
  });
});

test("a record's changes go out with the next tree, made with document.createElement too; React's commit of a prop wins over them", async () => {
  let el: any;
  let set: (n: number) => void = noop;
  let rerender = noop;
  function Panel() {
    const [n, setN] = useState(0);
    const [, setM] = useState(0);
    set = setN;
    rerender = () => setM((m: number) => m + 1);
    const box = useRef(null);
    useEffect(() => void (el = box.current), []);
    // An inline handler and a new style object on every render, as plugins write them.
    return h("main", null, h("div", { ref: box, className: `n${n}`, onClick: () => {}, style: { color: n ? "green" : "red" } }, "React's"), h("aside"));
  }
  const r = root(h(Panel));
  el.setAttribute("aria-busy", "true");
  el.classList.add("on");
  el.style.marginLeft = "4px";
  el.style.setProperty("--x", "1");
  el.style.color = "blue";
  const extra = g.document.createElement("span");
  extra.textContent = "mine";
  el.appendChild(extra);
  await turn();
  const div = () => plain((r.tree as any).children[0].children[0]);
  assert.deepEqual(div(), {
    tag: "div", ref: true,
    props: { class: "n0 on", onClick: "h", "aria-busy": "true", style: { color: "blue", "margin-left": "4px", "--x": "1" } },
    children: [{ text: "React's" }, { tag: "span", children: [{ text: "mine" }] }],
  });
  // Moved to another parent: it leaves the first.
  el.parentElement.querySelector("aside").appendChild(extra);
  await turn();
  assert.deepEqual(plain((r.tree as any).children[0].children[1]), { tag: "aside", children: [{ tag: "span", children: [{ text: "mine" }] }] });
  assert.deepEqual(div().children, [{ text: "React's" }]);
  extra.remove();
  assert.deepEqual([extra.parentElement, extra.isConnected], [null, false]);
  // A render that changes only the handler keeps every change; React's change of a prop or a style property wins over it.
  rerender();
  await turn();
  assert.deepEqual(div().props, { class: "n0 on", onClick: "h", "aria-busy": "true", style: { color: "blue", "margin-left": "4px", "--x": "1" } });
  set(1);
  await turn();
  assert.deepEqual(div().props, { class: "n1", onClick: "h", "aria-busy": "true", style: { color: "green", "margin-left": "4px", "--x": "1" } });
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
  section.scrollIntoView(false);
  await turn();
  const key = (n: any) => n.key;
  assert.deepEqual((host.calls as { params: any }[]).map((c) => c.params), [
    { surface: "quickAccessTab", id: "main", inst: 1, key: key(tree.children[0].children[0]), op: "play" },
    { surface: "quickAccessTab", id: "main", inst: 1, key: key(tree.children[0].children[0]), op: "pause" },
    { surface: "quickAccessTab", id: "main", inst: 1, key: key(tree.children[0]), op: "scrollIntoView", args: { block: "center", behavior: "smooth" } },
    { surface: "quickAccessTab", id: "main", inst: 1, key: key(tree.children[0]), op: "scrollTo", args: { left: 40, behavior: "smooth" } },
    { surface: "quickAccessTab", id: "main", inst: 1, key: key(tree.children[0]), op: "focus" },
    { surface: "quickAccessTab", id: "main", inst: 1, key: key(tree.children[0]), op: "scrollIntoView", args: { block: "end" } },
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
  assert.equal((r.tree as any).children[0].children[1].ref, undefined, "the mark goes once its calls are answered");
});

test("a ui.ref call stops waiting when its node leaves the tree or after 5 s; a refused one waits once more; boxes are only the tree's", async () => {
  host.reset();
  let refuse = 1;
  host.answers["ui.ref"] = () => {
    if (refuse-- > 0) throw Object.assign(new Error("not a node a ref holds"), { code: "EINVAL" });
    return {};
  };
  let set: (b: boolean) => void = noop;
  let list: any;
  let item: any;
  function Box() {
    const [shown, setShown] = useState(true);
    set = setShown;
    const l = useRef(null);
    const i = useRef(null);
    useEffect(() => void ((list = l.current), (item = i.current)), []);
    return h("ul", { ref: l }, shown && h("li", { ref: i }, "a"), h("li", null, "b"));
  }
  const r = root(h(Box));
  const [ul] = (r.tree as any).children;
  const gone = assert.rejects(item.host("focus"), { code: "EINVAL" }, "its node left the tree");
  set(false);
  await turn();
  await gone;
  assert.deepEqual(host.calls, []);
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const late = assert.rejects(list.host("focus"), { code: "ETIMEDOUT" });
    mock.timers.tick(5000);
    await late;
  } finally {
    mock.timers.reset();
  }
  // A node found by a search: refused at first (shim-l3's box came from an older tree), sent again with the next box.
  const b = list.querySelector("li");
  const asked = b.host("focus");
  await turn();
  const li = (r.tree as any).children[0].children[0];
  laid(r, { boxes: { [li.key]: [0, 0, 1, 1, 0, 0, 1, 1], [ul.key]: [0, 0, 1, 1, 0, 0, 1, 1], gone: [0, 0, 1, 1, 0, 0, 1, 1] } });
  await turn();
  assert.equal(host.calls.length, 1);
  laid(r, { boxes: { [li.key]: [0, 0, 2, 2, 0, 0, 2, 2] } });
  await asked;
  assert.equal(host.calls.length, 2);
  assert.deepEqual(Object.keys(r.boxes!).sort(), [li.key, ul.key].sort(), "boxes of nodes the tree holds");
});

test("searches mark no more nodes than hostd takes: with 100 nodes with ref, a search's call waits for a mark to go", async () => {
  host.reset();
  host.answers["ui.ref"] = () => ({});
  let list: any;
  let set: (n: number) => void = noop;
  function List() {
    const [n, setN] = useState(150);
    set = setN;
    const l = useRef(null);
    useEffect(() => void (list = l.current), []);
    return h("ul", { ref: l }, ...Array.from({ length: n }, (_, k) => h("li", { key: k }, `${k}`)));
  }
  const r = root(h(List));
  const calls = list.querySelectorAll("li").map((li: any) => li.host("scrollIntoView"));
  const gone = assert.rejects(calls.pop(), { code: "EINVAL" }, "a node that left while its call waited");
  await turn();
  set(149);
  await turn();
  const refs = (): string[] => (r.tree as any).children[0].children.filter((c: any) => c.ref).map((c: any) => c.key);
  const box = (keys: string[]) => laid(r, { boxes: Object.fromEntries(keys.map((k) => [k, [0, 0, 1, 1, 0, 0, 1, 1]])) });
  const first = refs();
  assert.equal(first.length, 99, "99 and the list a ref holds");
  box(first);
  await turn();
  assert.equal(host.calls.length, 99);
  await gone;
  const next = refs();
  assert.equal(next.length, 50, "the rest, once the first marks went");
  assert.ok(!next.some((k) => first.includes(k)));
  box(next);
  await Promise.all(calls);
  assert.equal(host.calls.length, 149);

  // 99 nodes refs hold and one search's mark: another call on the marked node does not wait; of two calls waiting, the
  // first one's node leaves, and the second still goes.
  host.reset();
  let keep: (k: number[]) => void = noop;
  function Held() {
    const [ks, setKs] = useState([0, 1, 2]);
    keep = setKs;
    const l = useRef(null);
    useEffect(() => void (list = l.current), []);
    return h("ul", { ref: l }, ...Array.from({ length: 98 }, (_, k) => h("li", { key: `r${k}`, ref: noop })), ...ks.map((k: number) => h("p", { key: k }, `${k}`)));
  }
  const held = root(h(Held));
  const [p0, p1, p2] = list.querySelectorAll("p").map((p: any) => p.host("focus"));
  const again = list.querySelector("p").host("blur");
  const left = assert.rejects(p1, { code: "EINVAL" });
  await turn();
  keep([0, 2]);
  await turn();
  const marked = (): string[] => (held.tree as any).children[0].children.filter((c: any) => c.tag === "p" && c.ref).map((c: any) => c.key);
  laid(held, { boxes: Object.fromEntries(marked().map((k) => [k, [0, 0, 1, 1, 0, 0, 1, 1]])) });
  await Promise.all([p0, again, left]);
  assert.deepEqual((host.calls as { params: any }[]).map((c) => c.params.op), ["focus", "blur"]);
  await turn();
  laid(held, { boxes: Object.fromEntries(marked().map((k) => [k, [0, 0, 1, 1, 0, 0, 1, 1]])) });
  await p2;
  assert.equal(host.calls.length, 3);

  // Calls still waiting for room when their root unmounts fail (EINVAL), though the mark's own call is never answered.
  host.answers["ui.ref"] = () => new Promise(noop);
  const doomed = root(h(Held));
  const [sent, ...rest] = list.querySelectorAll("p").map((p: any) => p.host("focus"));
  const waits = rest.map((w: Promise<unknown>) => assert.rejects(w, { code: "EINVAL" }));
  await turn();
  laid(doomed, { boxes: Object.fromEntries(((doomed.tree as any).children[0].children as any[]).filter((c) => c.tag === "p" && c.ref).map((c) => [c.key, [0, 0, 1, 1, 0, 0, 1, 1]])) });
  await turn();
  assert.equal(host.calls.length, 4, "the first is with hostd");
  unmount(doomed);
  await Promise.all(waits);
  void sent;
  host.answers["ui.ref"] = () => ({});

  // The plugin's own refs hold 100 nodes: a search's call fails at once (EBUSY), since hostd would refuse the tree.
  function Full() {
    const l = useRef(null);
    useEffect(() => void (list = l.current), []);
    return h("ul", { ref: l }, ...Array.from({ length: 99 }, (_, k) => h("li", { key: k, ref: noop })), h("p", null, "p"));
  }
  root(h(Full));
  await assert.rejects(list.querySelector("p").host("focus"), { code: "EBUSY" });
  assert.equal(host.calls.length, 4);
});

test("layout reads come from the last layout report; window's size and resize follow its view; the layer's node gets toggle", async () => {
  let strip: any;
  const toggles: string[] = [];
  function Strip() {
    const s = useRef(null);
    useEffect(() => void (strip = s.current), []);
    return h("div", { ref: s, onToggle: (e: any) => toggles.push(e.newState) }, h("img", { src: "asset:a.png" }), h("img", { src: "asset:b.png" }));
  }
  host.reset();
  host.answers["ui.ref"] = () => ({});
  const r = root(h(Strip));
  const changes: string[] = [];
  g.document.addEventListener("fullscreenchange", () => changes.push(`document ${g.document.fullscreenElement?.tagName ?? null}`));
  assert.equal(strip.offsetParent, null, "an empty box before the first report");
  assert.deepEqual(strip.getBoundingClientRect(), { x: 0, y: 0, width: 0, height: 0, left: 0, top: 0, right: 0, bottom: 0 });
  const [a, b] = strip.children;
  let resized = 0;
  g.addEventListener("resize", () => resized++);
  laid(r, { view: { w: 1280, h: 800 }, boxes: { [strip.i.id]: [10, 20, 400, 100, 30, 0, 900, 100], [b.i.id]: [210, 20, 190, 100, 0, 0, 190, 100] }, layer: null });
  assert.equal(resized, 0, "the same size as before the first report");
  strip.addEventListener("fullscreenchange", (e: any) => changes.push(`node ${e.newState}`));
  laid(r, { view: { w: 1920, h: 1080 }, boxes: {}, layer: `${strip.i.id}` });
  assert.deepEqual([g.innerWidth, g.innerHeight, resized], [1920, 1080, 1]);
  // b's box is 200 px right of the strip's, which is scrolled 30 px: from the strip's content it is 230 px in.
  assert.deepEqual([strip.offsetParent !== null, strip.clientWidth, strip.scrollLeft, strip.scrollWidth, b.offsetLeft, b.offsetWidth, a.offsetWidth], [true, 400, 30, 900, 230, 190, 0]);
  assert.deepEqual(strip.getBoundingClientRect(), { x: 10, y: 20, width: 400, height: 100, left: 10, top: 20, right: 410, bottom: 120 });
  laid(r, { boxes: {}, layer: null });
  assert.deepEqual(toggles, ["open", "closed"]);
  assert.deepEqual(changes, ["node open", "document DIV", "node closed", "document null"]);
  strip.scrollLeft = 50;
  strip.scrollTop = 7;
  await turn();
  assert.deepEqual(host.calls.map((c) => c.params.args), [{ left: 50 }, { top: 7 }], "setting scrollLeft and scrollTop scrolls through ui.ref");
});

test("ResizeObserver and IntersectionObserver report from layout's boxes: a first time, then on a change", async () => {
  let el: any;
  const ref = (n: any) => void (el = n);
  const r = root(h("div", { ref }));
  const sizes: number[][] = [];
  const seen: [boolean, number][] = [];
  const resize = new g.ResizeObserver((es: any[]) => sizes.push(...es.map((e) => [e.contentRect.width, e.contentRect.height])));
  const within = new g.IntersectionObserver((es: any[]) => seen.push(...es.map((e) => [e.isIntersecting, e.intersectionRatio] as [boolean, number])), { threshold: [0, 0.5], rootMargin: "100px 0px", root: el.parentElement ?? g.document.body });
  resize.observe(el);
  within.observe(el);
  await turn();
  assert.deepEqual([sizes, seen], [[], []], "nothing before the first box");
  const at = (y: number, height = 200) => laid(r, { view: { w: 1280, h: 800 }, boxes: { [el.i.id]: [0, y, 100, height, 0, 0, 100, height] } });
  at(1000);
  at(850);
  at(840);
  at(700);
  assert.deepEqual(sizes, [[100, 200]], "a move is no resize");
  assert.deepEqual(seen, [[false, 0], [true, 0.25], [true, 1]], "only when a threshold is crossed, the margin counted");
  at(900, 0);
  assert.deepEqual([sizes.length, seen.length], [2, 3], "an empty box at the margin's edge is in view");
  within.unobserve(el);
  resize.disconnect();
  at(5000);
  assert.deepEqual([sizes.length, seen.length], [2, 3]);
});

test("observers: a repeated observe is ignored, a first check waits a frame, one that throws stops no other, each surface has its own window", async () => {
  let el: any;
  const r = root(h("div", { ref: (n: any) => n && (el = n) }));
  const other = root(h("p"));
  const seen: string[] = [];
  const box = { [el.i.id]: [400, 300, 100, 200, 0, 0, 100, 200] };
  laid(r, { view: { w: 1280, h: 800 }, boxes: box });
  const bad = new g.ResizeObserver(() => {
    throw new Error("expected by the test");
  });
  const again = new g.ResizeObserver((_: unknown, o: any) => {
    seen.push("size");
    o.disconnect();
    if (seen.length < 50) o.observe(el);
  });
  const half = new g.IntersectionObserver(([e]: any[]) => seen.push(`${e.isIntersecting}`), { threshold: 0.5 });
  for (const o of [bad, again, half, half]) o.observe(el);
  await turn();
  assert.deepEqual(seen, []);
  laid(other, { view: { w: 300, h: 250 } });
  assert.deepEqual(seen, ["size", "true"], "once each, in the window of its own surface");
  laid(r, { boxes: { [el.i.id]: [400, 750, 100, 200, 0, 0, 100, 200] } });
  assert.deepEqual(seen.filter((s) => s !== "size"), ["true", "false"], "a quarter in view is under the threshold");
  for (const o of [bad, again, half]) o.disconnect();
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

  const found = root(h("div", { id: "found", className: "k" }, h("span", { className: "k" })));
  assert.equal(g.document.getElementById("found").tagName, "DIV");
  const sheet = g.document.createElement("style");
  sheet.innerHTML = ".s {}";
  assert.deepEqual([sheet.textContent, sheet.innerHTML], [".s {}", ".s {}"], "a style element's innerHTML is its text");
  const gradient = g.document.createElementNS("http://www.w3.org/2000/svg", "linearGradient");
  g.document.getElementById("found").appendChild(gradient);
  await turn();
  assert.equal((found.tree as any).children[0].children[1].tag, "linearGradient", "createElementNS keeps the name's case");
  assert.equal(g.document.querySelectorAll(".k").length, 2);
  assert.equal(g.document.getElementById("missing"), null);
  assert.throws(() => g.document.querySelector("div:first-child"), { code: "ENOTSUP" });
  unmount(found);
  assert.equal(g.document.getElementById("found"), null, "an unmounted tree is not searched");
  assert.equal(elementRoots.has(found), false, "nor kept");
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
