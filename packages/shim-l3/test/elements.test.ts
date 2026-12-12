// SPDX-License-Identifier: GPL-2.0-or-later
// The element look's pure parts (SPEC §6.8, §6.9): class tokens, checked CSS as shim-l3 applies it
// (tokens in class selectors only, host media as blob: URLs), and the `value` of an event (rule 6).
import assert from "node:assert/strict";
import { test } from "node:test";
import { Elements } from "../src/elements";
import { componentValue, eventValue } from "../src/render/elements";
import type { Resolution } from "../src/resolver";

const res = (values: Record<string, unknown>): Resolution => ({ value: (id: string) => values[id] }) as unknown as Resolution;
const E = new Elements(res({ "classes.gamepadDialogClasses": { FieldLabel: "a1-b", Field: "c2" }, "component.dialogBody": "DialogBody" }), undefined, () => null);

test("class tokens: a mapped token becomes Steam's class; an unmapped one, or another class, stays", () => {
  assert.equal(E.classes("x bs-gamepadDialogClasses-FieldLabel  bs-staticClasses-Title bs-gamepadDialogClasses-Nope"), "x a1-b bs-staticClasses-Title bs-gamepadDialogClasses-Nope");
  assert.equal(E.classes(3), undefined);
  assert.equal(E.steam.get("DialogBody"), "DialogBody");
  assert.match(E.missing()!, /drawn as a div: Focusable, .*class tokens as written: staticClasses, quickAccessMenuClasses/);
  assert.doesNotMatch(E.missing()!, /DialogBody\b|gamepadDialogClasses/);
});

test("checked CSS: class selectors' tokens mapped, never inside strings; host media as blob: URLs or about:invalid", () => {
  const media = (r: string): string | null => (r === "asset:a.png" ? "blob:https://steamloopback.host/1" : null);
  const css = `@scope ([data-bs-plugin="p"]) { :scope .bs-gamepadDialogClasses-FieldLabel.bs-gamepadDialogClasses-Field, :scope .bs-gamepadDialogClasses-FieldLabelX { content: ".bs-gamepadDialogClasses-Field"; background: url("asset:a.png"), url("data-sha256:${"0".repeat(64)}"), image-set("asset:b.png" 1x); } }`;
  assert.equal(
    E.css(css, media),
    `@scope ([data-bs-plugin="p"]) { :scope .a1-b.c2, :scope .bs-gamepadDialogClasses-FieldLabelX { content: ".bs-gamepadDialogClasses-Field"; background: url("blob:https://steamloopback.host/1"), url("about:invalid"), image-set("about:invalid" 1x); } }`,
  );
  // a string that only looks like a reference stays; an escaped quote does not end a string
  assert.equal(E.css(`a { content: "x\\" .bs-gamepadDialogClasses-Field"; }`, media), `a { content: "x\\" .bs-gamepadDialogClasses-Field"; }`);
});

test("values: a component's first argument and an element event, cut down to 1 KiB", () => {
  assert.equal(componentValue("ToggleField", "onChange", true), true);
  assert.equal(componentValue("SliderField", "onChange", 4), 4);
  assert.equal(componentValue("SliderField", "onChange", Number.NaN), undefined);
  assert.deepEqual(componentValue("Dropdown", "onChange", { data: 2, label: "Two", extra: { a: 1 } }), { data: 2 });
  assert.deepEqual(componentValue("DropdownItem", "onChange", { data: 0 }), { data: 0 });
  assert.deepEqual(componentValue("Focusable", "onOKButton", { detail: { button: 1, is_repeat: false }, target: {} }), { detail: { button: 1 } });
  assert.equal(componentValue("Focusable", "onActivate", { some: "object" }), undefined);
  assert.equal(componentValue("Focusable", "onActivate", undefined), undefined);
  const change = { type: "change", target: { value: "Ada", checked: false, scrollLeft: 0, scrollTop: 3, secret: "no" }, nativeEvent: { key: "a" }, view: {} };
  assert.deepEqual(componentValue("TextField", "onChange", change), { type: "change", target: { value: "Ada", checked: false }, key: "a", scrollLeft: 0, scrollTop: 3 });
  const video = { type: "timeupdate", target: { currentTime: 1.5, duration: 9, paused: false, value: undefined } };
  assert.deepEqual(eventValue(video), { type: "timeupdate", currentTime: 1.5, duration: 9, paused: false });
  const long = eventValue({ type: "input", target: { value: "é".repeat(2000) } })!;
  assert.ok(JSON.stringify(long).length <= 1024 && (long["target"] as { value: string }).value.length > 900, JSON.stringify(long).length.toString());
  assert.equal(eventValue("not an event"), undefined);
});
