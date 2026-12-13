// SPDX-License-Identifier: MIT
// The component map of SPEC §5.6: the §6 node each Decky component becomes, every tree checked as hostd
// checks it; React keys as §6 keys; only the instances a commit changed are drawn again.
import assert from "node:assert/strict";
import { test } from "node:test";
import { createElement as h, Fragment, Suspense, useEffect, useRef, useState } from "react";
import * as ui from "../src/index.js";
import { mount, text, update, type Node } from "../src/renderer.js";
import { turn, valid } from "./helpers.js";

/** What the elements draw: the children of their panel. */
const draw = (...elements: unknown[]): Node[] => valid(mount(h(Fragment, null, ...elements), () => {}).tree).children;
const H = /^h:\d+$/;
const noop = () => {};

test("PanelSection is a section; PanelSectionRow draws its children", () => {
  assert.deepEqual(draw(h(ui.PanelSection, { title: "Main" }, h(ui.PanelSectionRow, null, "Hello"))), [{ type: "section", title: "Main", children: [{ type: "text", text: "Hello" }] }]);
});

test("texts of neighbouring elements are drawn apart: a label and its value, a title and its details (the VM device test)", () => {
  const [row, rich] = draw(
    h(ui.Focusable, null, h("span", null, "Steam Deck"), h("span", null, "Verified")),
    h("div", null, h("b", null, "Version 3.30.1 Hotfix Now Live!"), h("span", null, "Community Announcements"), " · 10/28", h("span", null, "Bold"), " text"),
  );
  assert.deepEqual(row, { type: "column", children: [{ type: "text", text: "Steam Deck Verified" }] });
  assert.deepEqual(rich, { type: "text", text: "Version 3.30.1 Hotfix Now Live! Community Announcements · 10/28 Bold text" });
  // a label made of elements; strings next to each other kept as written (`{first}{last}`)
  assert.equal(text([h("span", null, "Reviews"), h("span", null, "30544")]), "Reviews 30544");
  assert.equal(text(["Up", "date"]), "Update");
  // inline elements are part of the line, and punctuation takes no space before it (the bug-fix review)
  assert.equal(text(["Uninstall ", h("b", null, "Notes"), "?"]), "Uninstall Notes?");
  assert.equal(text([h("b", null, "Bath"), "ysphere"]), "Bathysphere");
  const [line] = draw(h("div", null, "Click ", h("a", { href: "https://example.com/" }, "here"), ". ", h("span", null, "Then"), ": go"));
  assert.deepEqual(line, { type: "text", text: "Click here. Then: go" });
});

test("Focusable is a row with flow-children horizontal, else a column; with handlers around no controls, a card", () => {
  const [row, column, card] = draw(
    h(ui.Focusable, { "flow-children": "horizontal" }, h(ui.DialogButton, { onClick: noop }, "A")),
    h(ui.Focusable, null, "Text"),
    h(ui.Focusable, { onActivate: noop, onOKActionDescription: "Open", onSecondaryButton: noop, onSecondaryActionDescription: "Delete", onOptionsButton: noop, onMenuButton: noop }, "Item"),
  );
  assert.equal(row!.type, "row");
  assert.equal(row!.children![0]!.type, "button");
  assert.deepEqual(column, { type: "column", children: [{ type: "text", text: "Text" }] });
  assert.equal(card!.type, "card");
  assert.match(card!.onClick, H);
  assert.equal(card!.actionLabel, "Open");
  assert.deepEqual(Object.keys(card!.actions), ["secondary", "options"]);
  assert.equal(card!.actions.secondary.label, "Delete");
  assert.equal(card!.actions.options.label, "Options");
  assert.match(card!.actions.secondary.handler, H);
  assert.deepEqual(card!.children, [{ type: "text", text: "Item" }]);
});

test("ButtonItem and DialogButton are buttons, with label and description as text beside them", () => {
  const [label, button, description, primary, secondary] = draw(
    h(ui.ButtonItem, { label: "Network", description: "Reconnects", disabled: true, onClick: noop }, "Reconnect"),
    h(ui.DialogButtonPrimary, { onClick: noop }, "Save"),
    h(ui.DialogButtonSecondary, { onClick: noop, onOKActionDescription: "Discard it" }, "Discard"),
  );
  assert.deepEqual(label, { type: "text", text: "Network" });
  assert.equal(button!.type, "button");
  assert.equal(button!.label, "Reconnect");
  assert.equal(button!.disabled, true);
  assert.match(button!.onClick, H);
  assert.deepEqual(description, { type: "text", text: "Reconnects" });
  assert.equal(primary!.variant, "primary");
  assert.equal(secondary!.variant, "secondary");
  assert.equal(secondary!.actionLabel, "Discard it");
  assert.equal(draw(h(ui.DialogButton, { onClick: noop }, h("svg", null)))[0]!.label, "", "an icon is not drawn");
  // EnhancedGV's gallery strip: a thumbnail, with or without a title.
  const [thumb] = draw(h(ui.DialogButton, { onClick: noop }, h("img", { src: "https://cdn.example.com/t.jpg" }), h("svg"), h("div", null, "Trailer")));
  assert.deepEqual({ ...thumb, onClick: 0 }, { type: "card", onClick: 0, children: [{ type: "image", src: "https://cdn.example.com/t.jpg", alt: "" }, { type: "text", text: "Trailer" }] });
  assert.match(thumb!.onClick, H);
  const [off] = draw(h(ui.DialogButton, { disabled: true, onClick: noop }, h("img", { src: "https://cdn.example.com/t.jpg" })));
  assert.equal(off!.type, "button", "a disabled thumbnail stays a disabled button");
  assert.equal(off!.disabled, true);
});

test("ToggleField, Toggle and DialogCheckbox are toggles", () => {
  const [field, toggle, box] = draw(
    h(ui.ToggleField, { label: "Wi-Fi", description: "Radio", checked: true, onChange: noop }),
    h(ui.Toggle, { value: true, disabled: true, onChange: noop }),
    h(ui.DialogCheckbox, { label: "Agree", checked: false, onChange: noop }),
  );
  assert.deepEqual({ ...field, onChange: 0 }, { type: "toggle", label: "Wi-Fi", description: "Radio", value: true, onChange: 0 });
  assert.deepEqual({ ...toggle, onChange: 0 }, { type: "toggle", label: "", value: true, disabled: true, onChange: 0 });
  assert.equal(box!.value, false);
});

test("SliderField is a slider: notchLabels as notches, showValue as valueLabel, description beside it", () => {
  const notchLabels = [{ notchIndex: 0, label: "Low" }, { notchIndex: 1, label: "Mid" }, { notchIndex: 2, label: "High" }];
  const [slider, description] = draw(h(ui.SliderField, { label: "Level", value: 1, min: 0, max: 2, step: 1, notchCount: 3, notchLabels, showValue: true, valueSuffix: "x", description: "How much", onChange: noop }));
  assert.deepEqual({ ...slider, onChange: 0 }, {
    type: "slider", label: "Level", min: 0, max: 2, step: 1, value: 1, valueLabel: "1x",
    notches: [{ value: 0, label: "Low" }, { value: 1, label: "Mid" }, { value: 2, label: "High" }], onChange: 0,
  });
  assert.deepEqual(description, { type: "text", text: "How much" });
  const [clamped] = draw(h(ui.SliderField, { label: "Out", value: 50, min: 0, max: 10, onChange: noop }));
  assert.equal(clamped!.value, 10, "a value outside the range is drawn at its end, so the tree stays valid");
});

test("DropdownItem and Dropdown are selects with options by index, and a placeholder when none is selected", () => {
  const rgOptions = [{ data: "a", label: "Auto" }, { data: { mode: 2 }, label: h("span", null, "Manual") }];
  const [item, description, dropdown] = draw(
    h(ui.DropdownItem, { label: "Mode", rgOptions, selectedOption: "a", description: "How", onChange: noop }),
    h(ui.Dropdown, { rgOptions, selectedOption: "none", strDefaultLabel: "Pick one", onChange: noop }),
  );
  assert.deepEqual({ ...item, onChange: 0 }, { type: "select", label: "Mode", options: [{ value: "0", label: "Auto" }, { value: "1", label: "Manual" }], value: "0", onChange: 0 });
  assert.deepEqual(description, { type: "text", text: "How" });
  assert.deepEqual(dropdown!.options[0], { value: "", label: "Pick one" });
  assert.equal(dropdown!.value, "");
});

test("TextField is a textField; bIsPassword is secret", () => {
  const [field, description] = draw(h(ui.TextField, { label: "Key", value: "abc", bIsPassword: true, description: "Your key", onChange: noop }));
  assert.deepEqual({ ...field, onChange: 0 }, { type: "textField", label: "Key", value: "abc", secret: true, onChange: 0 });
  assert.deepEqual(description, { type: "text", text: "Your key" });
  assert.equal(draw(h(ui.TextField, { label: "Name", defaultValue: "x" }))[0]!.value, "x");
});

test("Field is a field, or a listItem when it has onClick or onActivate", () => {
  const [field, description, item, button] = draw(
    h(ui.Field, { label: "Address", description: "IPv4" }, "10.0.0.2"),
    h(ui.Field, { label: "Guide", description: "Open it", onActivate: noop, onSecondaryButton: noop }, h(ui.DialogButton, { onClick: noop }, "Go")),
  );
  assert.deepEqual(field, { type: "field", label: "Address", value: "10.0.0.2" });
  assert.deepEqual(description, { type: "text", text: "IPv4" });
  assert.equal(item!.type, "listItem");
  assert.equal(item!.label, "Guide");
  assert.equal(item!.description, "Open it");
  assert.match(item!.onClick, H);
  assert.equal(item!.actions.secondary.label, "More");
  assert.equal(button!.type, "button", "controls inside a Field are drawn after it");
  assert.deepEqual(draw(h(ui.Field, null, "Only text")), [{ type: "text", text: "Only text" }]);
});

test("Spinner and SteamSpinner are busy progress, ProgressBar* progress, Marquee text that does not wrap", () => {
  assert.deepEqual(
    draw(
      h(ui.Spinner),
      h(ui.SteamSpinner),
      h(ui.ProgressBar, { nProgress: 40 }),
      h(ui.ProgressBarWithInfo, { nProgress: 150, sOperationText: "Copying" }),
      h(ui.ProgressBarItem, { indeterminate: true, label: "Waiting" }),
      h(ui.Marquee, null, "Now playing"),
    ),
    [
      { type: "progress", value: null },
      { type: "progress", value: null },
      { type: "progress", value: 0.4 },
      { type: "progress", value: 1, label: "Copying" },
      { type: "progress", value: null, label: "Waiting" },
      { type: "text", text: "Now playing", wrap: false },
    ],
  );
});

test("text elements are one text per block; a div holding controls is a column; img is an image", () => {
  assert.deepEqual(
    draw(
      h("div", null, "Hello ", h("strong", null, "world"), h("br"), "again"),
      h("div", null, h("p", null, "One"), h("h2", null, "Two"), h("ul", null, h("li", null, "Three"))),
      h("div", null, h("span", null, "Label"), h(ui.Toggle, { value: false, onChange: noop })),
      h("img", { src: "asset:assets/logo.png", alt: "Logo" }),
      h("img", { src: "" }),
    ).map((n) => (n.type === "column" ? { ...n, children: n.children!.map((c) => c.type) } : n)),
    [
      { type: "text", text: "Hello world\nagain" },
      { type: "text", text: "One" },
      { type: "text", text: "Two" },
      { type: "text", text: "Three" },
      { type: "column", children: ["text", "toggle"] },
      { type: "image", src: "asset:assets/logo.png", alt: "Logo" },
    ],
  );
});

test("svg, canvas, audio and style are not drawn; any other component draws its children", () => {
  assert.deepEqual(
    draw(h("svg", null, h("path")), h("canvas"), h("audio"), h("style", null, ".x{}"), h(ui.DialogBody, null, h(ui.Menu, null, "Inside"))),
    [{ type: "text", text: "Inside" }],
  );
});

test("the text of sibling components is not joined: each draws its own", () => {
  const [section] = draw(h(ui.PanelSection, { title: "Info" }, h(ui.PanelSectionRow, null, "Battery: 80%"), h(ui.PanelSectionRow, null, "Temp: ", h("span", null, "50C"))));
  assert.deepEqual(section!.children, [{ type: "text", text: "Battery: 80%" }, { type: "text", text: "Temp: 50C" }]);
});

test("content past §6's limits is drawn within them: long text in pieces, 64 options, 32 notches", () => {
  const long = "é".repeat(2500) + "x".repeat(4000);
  const pieces = draw(h("div", null, long));
  assert.equal(pieces.map((n) => n.text).join(""), long);
  assert.ok(pieces.every((n) => new TextEncoder().encode(n.text).length <= 4096), "each text is at most 4 KiB of UTF-8");
  const rgOptions = Array.from({ length: 100 }, (_, k) => ({ data: k, label: `Game ${k}` }));
  const [none, picked, exact] = draw(
    h(ui.DropdownItem, { label: "Game", rgOptions, strDefaultLabel: "Pick one", onChange: noop }),
    h(ui.Dropdown, { rgOptions, selectedOption: 80, onChange: noop }),
    h(ui.Dropdown, { rgOptions: rgOptions.slice(0, 64), onChange: noop }),
  );
  assert.deepEqual([none!.options.length, none!.options[0], none!.options.at(-1)], [64, { value: "", label: "Pick one" }, { value: "62", label: "Game 62" }]);
  assert.deepEqual([picked!.options.length, picked!.value, picked!.options.at(-1)], [64, "80", { value: "80", label: "Game 80" }], "the selected option is kept");
  assert.equal(exact!.options.length, 64);
  const notchLabels = Array.from({ length: 40 }, (_, k) => ({ notchIndex: k, label: `${k}` }));
  assert.equal(draw(h(ui.SliderField, { label: "Fine", value: 0, min: 0, max: 39, notchCount: 40, notchLabels, onChange: noop }))[0]!.notches.length, 32);
});

test("a ref holds an element shown in place whose DOM methods do nothing; it holds no element, and its document has none focused", () => {
  const seen: unknown[] = [];
  function Settings() {
    const top: any = useRef(null);
    useEffect(() => {
      top.current?.focus();
      top.current.blur();
      top.current.scrollIntoView({ block: "start" });
      top.current.style.opacity = "0.5";
      seen.push(top.current.getBoundingClientRect().height, top.current);
      // EnhancedGV's gallery and description, in effects.
      const strip = top.current;
      if (!strip.contains(strip.ownerDocument.activeElement)) strip.scrollTo({ left: strip.children[0]?.offsetLeft ?? 0 });
      const win = strip.ownerDocument.defaultView;
      Array.from(strip.querySelectorAll("video")).forEach((v: any) => v.pause());
      void strip.play().then(() => strip.pause());
      // EnhancedGV's stall check: a host-owned video has data.
      assert.ok(strip.readyState >= 2);
      seen.push(win === globalThis && strip.isConnected && strip.offsetParent !== null && strip.querySelector("p"));
    });
    return h("div", { ref: top, tabIndex: -1 }, h(ui.ToggleField, { label: "Badges", checked: true, onChange: noop }));
  }
  const root = mount(h(Settings), () => {});
  update(root, h(Settings));
  assert.equal(root.error, undefined);
  assert.equal(seen[0], 0);
  assert.equal(seen[2], null, "shown, in the plugin's window, and no element inside");
  assert.equal(seen[4], seen[1], "the same element on every render");
});

test("HTML set with dangerouslySetInnerHTML is rich text, which hostd sanitises; a Focusable around it is no card", () => {
  const html = "<p>Hi <b>there</b></p>";
  const [blocks, empty, long] = draw(
    h(ui.Focusable, { onActivate: noop }, h("div", { dangerouslySetInnerHTML: { __html: html } })),
    h(ui.Focusable, null, h("div", { dangerouslySetInnerHTML: { __html: " " } }), "after"),
    h("div", { dangerouslySetInnerHTML: { __html: `<p>${"é".repeat(150_000)}</p>` } }),
  );
  assert.deepEqual(blocks, { type: "column", children: [{ type: "richText", html }] });
  assert.deepEqual(empty, { type: "column", children: [{ type: "text", text: "after" }] });
  const bytes = new TextEncoder().encode(long!.html).length;
  assert.ok(bytes <= 256 << 10 && bytes > (256 << 10) - 4, "its first 256 KiB (§6.3), cut between characters");
});

test("video is a video with a key", () => {
  const [video] = draw(h("video", { poster: "https://cdn.example.com/p.jpg", loop: true }, h("source", { src: "https://cdn.example.com/v.webm", type: "video/webm" }), h("source", { src: "" })));
  assert.deepEqual({ ...video, key: 0 }, { type: "video", key: 0, poster: "https://cdn.example.com/p.jpg", sources: [{ url: "https://cdn.example.com/v.webm", type: "video/webm" }], autoplay: "off", loop: true });
});

test("ConfirmModal is a section with its description, its children and OK and Cancel", () => {
  const [section] = draw(h(ui.ConfirmModal, { strTitle: "Delete?", strDescription: "It goes for good.", strOKButtonText: "Delete", bDestructiveWarning: true, onOK: noop }, "Really"));
  assert.equal(section!.title, "Delete?");
  assert.deepEqual(section!.children!.slice(0, 2), [{ type: "text", text: "It goes for good." }, { type: "text", text: "Really" }]);
  const [ok, cancel] = section!.children![2]!.children!;
  assert.deepEqual([ok!.label, ok!.variant, cancel!.label], ["Delete", "danger", "Cancel"]);
  assert.equal(draw(h(ui.ConfirmModal, { bAlertDialog: true }))[0]!.children![0]!.children!.length, 1, "an alert has OK only");
});

test("React keys become §6 keys, unique in the tree, also for two keyed lists under one parent", () => {
  const list = () => ["a", "b"].map((k) => h(ui.PanelSectionRow, { key: k }, h(ui.ToggleField, { label: k, checked: false, onChange: noop })));
  const keys = draw(h(ui.PanelSection, { title: "Two lists" }, list(), list()))[0]!.children!.map((c) => c.key);
  assert.equal(keys.length, 4);
  assert.equal(new Set(keys).size, 4, JSON.stringify(keys));
});

test("content a Suspense boundary hides is not drawn; its fallback is", async () => {
  let ready = false;
  let wake = noop;
  const waiting = new Promise<void>((done) => (wake = done));
  function Slow() {
    if (!ready) throw waiting;
    return h(ui.Field, { label: "Loaded" }, "yes");
  }
  let set: (v: boolean) => void = noop;
  function Page() {
    const [slow, setSlow] = useState(false);
    set = setSlow;
    return h(Suspense, { fallback: h(ui.Spinner) }, h(ui.Field, { label: "Shown" }, "1"), slow && h(Slow));
  }
  const root = mount(h(Page), () => {});
  assert.deepEqual(valid(root.tree).children.map((n: Node) => n.type), ["field"]);
  set(true);
  await turn();
  assert.deepEqual(valid(root.tree).children, [{ type: "progress", value: null }], "the suspended content is hidden");
  ready = true;
  wake();
  await turn();
  await turn();
  assert.deepEqual(valid(root.tree).children.map((n: Node) => n.label), ["Shown", "Loaded"]);
});

test("after a commit only the instances that changed are drawn again", async () => {
  let set: (n: number) => void = noop;
  function Counter() {
    const [n, setN] = useState(0);
    set = setN;
    return h(Fragment, null, h(ui.PanelSection, { title: "Still" }, h(ui.Field, { label: "Fixed" }, "1")), h(ui.PanelSection, { title: "Moving" }, h(ui.Field, { label: "Count" }, `${n}`)));
  }
  const root = mount(h(Counter), () => {});
  const [still, moving] = root.tree!.children!;
  set(1);
  await turn();
  assert.equal(root.tree!.children![0], still, "the unchanged section keeps its node");
  assert.notEqual(root.tree!.children![1], moving);
  assert.equal(root.tree!.children![1]!.children![0]!.value, "1");
});
