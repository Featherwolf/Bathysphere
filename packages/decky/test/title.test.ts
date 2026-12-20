// SPDX-License-Identifier: MIT
// `titleView` over the Quick Access panel (SPEC §5.6; a process of its own: `start` takes one plugin).
import assert from "node:assert/strict";
import { test } from "node:test";
import { createElement as h, Fragment } from "react";
import { host, valid } from "./helpers.js";
import * as decky from "../src/index.js";
import { start } from "../src/loader.js";

let titleView: unknown;
start(() => ({ get titleView() { return titleView; }, content: h(decky.PanelSection, { title: "Panel" }) }));

test("a title view with a component in it is drawn above the panel; a title in plain elements is not", async () => {
  await host.invoke("activate", {});
  const drawn = async (view: unknown, inst: number) => {
    titleView = view;
    const s = { surface: "quickAccessTab", id: "main", inst };
    const tree = valid(await host.invoke("render", s));
    await host.invoke("surface.closed", s);
    return JSON.stringify(tree);
  };
  assert.match(await drawn(h("div", null, "Title", h(decky.DialogButton, null, "Store")), 1), /Title.*Store.*Panel/);
  assert.doesNotMatch(await drawn(h(Fragment, null, h("div", null, h("b", null, "Title"))), 2), /Title/);
  assert.match(await drawn(undefined, 3), /Panel/);
});
