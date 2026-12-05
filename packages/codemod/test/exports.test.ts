// SPDX-License-Identifier: MIT
// The names the codemod routes imports to must be the names the compatibility runtime exports, and
// the plugin-callable table must match the shim's allowlist (SPEC §7.2).
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { API_EXPORTS, DOM_EXPORTS, REACT_DOM_EXPORTS, REACT_EXPORTS, UI_EXPORTS } from "@bathysphere/codemod";
import * as api from "../src/runtime/api";
import * as compat from "../src/runtime/compat";
import * as dom from "../src/runtime/dom";
import * as ui from "../src/runtime/ui";
import { callableModule, loadPluginCallable } from "../src/callable";
import { PLUGIN_CALLABLE, steamMapping } from "../src/mappings";
import { CALLABLE } from "../src/runtime/steam";
import { REPO, workDir } from "./helpers";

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

test("the plugin-callable methods are bathys-proto's export (schemas/gen/proto-tables.json) of crates/bathys-steam/plugin-callable.json", (t) => {
  const tables = join(REPO, "schemas", "gen", "proto-tables.json");
  const crate = join(REPO, "crates", "bathys-steam", "plugin-callable.json");
  if (!existsSync(tables) || !existsSync(crate)) return t.skip("the repository's tables are not in this checkout");
  const exported = (JSON.parse(readFileSync(tables, "utf8")) as { pluginCallable: { methods: Record<string, { permission: string }> } }).pluginCallable;
  const compiled = JSON.parse(readFileSync(crate, "utf8")) as { methods: Record<string, { permission: string }> };
  const perms = (l: { methods: Record<string, { permission: string }> }) => Object.fromEntries(Object.entries(l.methods).map(([k, v]) => [k, v.permission]));
  assert.deepEqual(PLUGIN_CALLABLE, perms(exported));
  assert.deepEqual(PLUGIN_CALLABLE, perms(compiled));
  assert.equal(steamMapping("Apps.GetPlaytime").confidence, "none");
  assert.match(steamMapping("Apps.GetPlaytime").mapping, /not on the plugin-callable allowlist/);
  assert.match(steamMapping("Apps.SetAppResolutionOverride").mapping, /steamWrites/);
  assert.equal(steamMapping("Downloads.RegisterForDownloadItems").confidence, "none", "a converted plugin gets no callbacks");
  // The runtime's default copy (used only for type checking) holds the list's reads and writes.
  const kinds = (JSON.parse(readFileSync(crate, "utf8")) as { methods: Record<string, { kind: string }> }).methods;
  assert.deepEqual(sorted(CALLABLE), sorted(Object.keys(PLUGIN_CALLABLE).filter((k) => kinds[k]!.kind !== "register")));
});

test("loadPluginCallable reads a list and callableModule writes the plugin's src/decky/callable.ts from it", () => {
  const dir = workDir("callable");
  mkdirSync(dir, { recursive: true });
  const file = join(dir, "plugin-callable.json");
  const entry = (permission: string, kind: string) => ({ permission, reason: "r", since: "1.2", kind, plugins: ["p"] });
  const methods = { "System.GetOSType": entry("system.info", "read"), "Apps.RegisterForGameActionStart": entry("steam.apps.read", "register") };
  writeFileSync(file, JSON.stringify({ schema: "bathysphere.plugin-callable/1", methods, stores: {} }));
  const list = loadPluginCallable([join(dir, "missing.json"), file]);
  assert.deepEqual(list.methods, { "System.GetOSType": { permission: "system.info", kind: "read" }, "Apps.RegisterForGameActionStart": { permission: "steam.apps.read", kind: "register" } });
  const mod = callableModule(list);
  assert.match(mod, /^\/\/ SPDX-License-Identifier: MIT\n/);
  assert.match(mod, /new Set<string>\(\["System.GetOSType"\]\)/, "a registration is not called through steam.call");
  writeFileSync(file, "{}");
  assert.deepEqual(loadPluginCallable([file]), { schema: "bathysphere.plugin-callable/1", methods: {}, stores: {} }, "not a list: nothing is callable");
});
