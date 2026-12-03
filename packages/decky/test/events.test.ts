// SPDX-License-Identifier: MIT
// Event round trips (SPEC §5.6): a `ui.event` value reaches the Decky prop as Decky passes it: a boolean,
// a number, the option object, `{target: {value}}` or a click-like event.
import assert from "node:assert/strict";
import { test } from "node:test";
import { createElement as h, Fragment } from "react";
import * as ui from "../src/index.js";
import { handlers, mount, unmount, update, type Node } from "../src/renderer.js";
import { valid } from "./helpers.js";

const draw = (...elements: unknown[]): Node[] => valid(mount(h(Fragment, null, ...elements), () => {}).tree).children;
const fire = (id: string, value?: unknown) => handlers.get(id)!(value);
const clickLike = (e: any) => {
  assert.equal(e.type, "click");
  assert.equal(typeof e.preventDefault, "function");
  assert.equal(typeof e.stopPropagation, "function");
  assert.ok(e.target && e.currentTarget);
};

test("controls give the Decky props the values Decky passes", () => {
  const got: Record<string, any> = {};
  const on = (name: string) => (v: unknown) => void (got[name] = v);
  const rgOptions = [{ data: 1, label: "One" }, { data: { two: 2 }, label: "Two" }];
  const [button, toggle, slider, select, field, item, card] = draw(
    h(ui.ButtonItem, { onClick: on("button") }, "Go"),
    h(ui.ToggleField, { label: "T", checked: false, onChange: on("toggle") }),
    h(ui.SliderField, { label: "S", value: 0, min: 0, max: 10, onChange: on("slider") }),
    h(ui.DropdownItem, { label: "D", rgOptions, selectedOption: 1, onChange: on("select") }),
    h(ui.TextField, { label: "F", value: "", onChange: on("text") }),
    h(ui.Field, { label: "L", onClick: on("field") }),
    h(ui.Focusable, { onActivate: on("focusable"), onSecondaryButton: on("secondary"), onOptionsButton: on("options") }, "C"),
  );
  fire(button!.onClick);
  clickLike(got.button);
  fire(toggle!.onChange, true);
  assert.equal(got.toggle, true);
  fire(slider!.onChange, 7);
  assert.equal(got.slider, 7);
  fire(select!.onChange, "1");
  assert.equal(got.select, rgOptions[1], "the option object itself");
  fire(field!.onChange, "abc");
  assert.equal(got.text.target.value, "abc");
  fire(item!.onClick);
  clickLike(got.field);
  fire(card!.onClick);
  clickLike(got.focusable);
  fire(card!.actions.secondary.handler);
  clickLike(got.secondary);
  fire(card!.actions.options.handler);
  clickLike(got.options);
});

test("the placeholder option calls nothing; an uncontrolled TextField keeps what was typed", () => {
  let calls = 0;
  const root = mount(h(Fragment, null, h(ui.Dropdown, { rgOptions: [{ data: "a", label: "A" }], onChange: () => calls++ }), h(ui.TextField, { label: "Name" })), () => {});
  const [select, field] = root.tree!.children!;
  fire(select!.onChange, "");
  assert.equal(calls, 0);
  fire(field!.onChange, "typed");
  assert.equal(root.children[1]!.typed, "typed");
});

test("a handler id stays while its instance lives, and goes when the instance is deleted", () => {
  const root = mount(h(ui.ToggleField, { label: "A", checked: false, onChange: () => {} }), () => {});
  const id = root.tree!.children![0]!.onChange;
  update(root, h(ui.ToggleField, { label: "A", checked: true, onChange: () => {} }));
  assert.equal(root.tree!.children![0]!.onChange, id);
  unmount(root);
  assert.equal(handlers.has(id), false);
});
