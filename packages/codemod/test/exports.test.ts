// SPDX-License-Identifier: MIT
// The names the codemod routes imports to must be the names the compatibility runtime exports, and
// the plugin-callable table must match the shim's allowlist (SPEC §7.2).
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { API_EXPORTS, DOM_EXPORTS, REACT_DOM_EXPORTS, REACT_EXPORTS, UI_EXPORTS } from "@bathysphere/codemod";
import * as api from "../src/runtime/api";
import * as compat from "../src/runtime/compat";
import * as dom from "../src/runtime/dom";
import * as ui from "../src/runtime/ui";
import { PLUGIN_CALLABLE } from "../src/mappings";
import { CALLABLE } from "../src/runtime/steam";
import { REPO } from "./helpers";

const sorted = (xs: Iterable<string>) => [...xs].sort();

test("@decky/ui stand-ins", () => {
  assert.deepEqual(sorted(UI_EXPORTS), sorted(Object.keys(ui)));
});

test("@decky/api stand-ins", () => {
  assert.deepEqual(sorted(API_EXPORTS), sorted(Object.keys(api)));
});

test("react and react-dom stand-ins exist in compat", () => {
  for (const n of [...REACT_EXPORTS, ...REACT_DOM_EXPORTS]) assert.ok(n in compat, n);
  for (const n of Object.keys(compat.React)) assert.ok(REACT_EXPORTS.includes(n) || ["createElement", "version"].includes(n), n);
});

test("browser stand-ins", () => {
  assert.deepEqual(sorted(DOM_EXPORTS), sorted(Object.keys(dom)));
});

test("the plugin-callable methods match packages/shim/src/plugin-callable.json", (t) => {
  const file = join(REPO, "packages", "shim", "src", "plugin-callable.json");
  if (!existsSync(file)) return t.skip("packages/shim is not in this checkout");
  const list = JSON.parse(readFileSync(file, "utf8")) as { methods: Record<string, { permission: string }> };
  assert.deepEqual(Object.fromEntries(Object.entries(list.methods).map(([k, v]) => [k, v.permission])), PLUGIN_CALLABLE);
  assert.deepEqual(sorted(CALLABLE), sorted(Object.keys(PLUGIN_CALLABLE)));
});
