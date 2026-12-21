// SPDX-License-Identifier: GPL-2.0-or-later
// bathys-port-check on its test fork (test/fixtures/fork: one of each thing it reports) and on hostd's end-to-end
// Decky fork (nothing), each built in a copy.
import assert from "node:assert/strict";
import { cpSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { check, format, main } from "../dist/cli.js";

const at = (p) => fileURLToPath(new URL(p, import.meta.url));
const copy = (dir) => {
  const t = mkdtempSync(join(tmpdir(), "port-check-"));
  cpSync(dir, t, { recursive: true });
  return t;
};
const lines = (fs) => (typeof fs === "string" ? fs : fs.map((f) => `${f.what}${f.at ? ` (${f.at})` : ""}: ${f.why}`));

test("the test fork: each section names what it should", async () => {
  const r = await check(copy(at("fixtures/fork")));
  assert.deepEqual(r.notes, []);
  assert.deepEqual(Object.fromEntries(Object.entries(r.sections).map(([k, v]) => [k, lines(v)])), {
    "Fails to draw": ["route page: render: EPLUGIN: Intl.RelativeTimeFormat is not available in Bathysphere yet"],
    Unsupported: [
      "findModuleChild (src/index.tsx:4): finds nothing: Steam's modules are not in the sandbox",
      "getComputedStyle (src/index.tsx:17): throws ENOTSUP",
      "SteamClient.System.ShutdownPC (src/index.tsx:19): refused (EPERM): not on the plugin-callable list",
      "Intl (src/index.tsx:25): throws ENOTSUP",
    ],
    "Falls back in Steam": [
      "Tabs (quickAccessTab main): drawn as a div on Steam's vite builds (Steam's is not found there)",
      "ReorderableList (quickAccessTab main): drawn as a div: not a component Bathysphere draws",
      "staticClasses: class tokens stay as written on Steam's vite builds (its map is not found there)",
      "gamepadDialogClasses: class tokens stay as written on Steam's vite builds (its map is not found there)",
    ],
    "Dropped by hostd's checks": [
      "stylesheet 1 (@font-face): rule dropped",
      "quickAccessTab main (/children/0/children/0: will-change: transform): declaration dropped",
      "quickAccessTab main (/children/0/children/10): element dropped",
    ],
    "Turned off by the paint budget": ["quickAccessTab main: blend: 1 turned off"],
  });
  assert.match(format(r), /^Port Check Fork 1\.0\.0: 13 to look at/);
});

/** A copy of the test fork with `index.tsx` edited. */
const fork = (edit) => {
  const dir = copy(at("fixtures/fork"));
  const file = join(dir, "src/index.tsx");
  writeFileSync(file, edit(readFileSync(file, "utf8")));
  return dir;
};

test("a fork whose definePlugin callback throws: the report says so, and its source is still read", async () => {
  const r = await check(fork((s) => s.replace("routerHook.addRoute(", "afterPatch({}, \"x\", () => undefined);\n  routerHook.addRoute(").replace("import { findModuleChild,", "import { afterPatch, findModuleChild,")));
  assert.match(lines(r.sections["Fails to draw"]).join(), /^activate: .*afterPatch is not available in Bathysphere yet/);
  assert.equal(lines(r.sections.Unsupported)[0], "afterPatch (src/index.tsx:4): throws ENOTSUP");
  assert.deepEqual(r.sections["Falls back in Steam"], []);
});

test("appStore without its permission, and what of Steam's stores is not there", async () => {
  const dir = fork((s) => `${s}\nexport const f = () => [window.appStore.allApps, (window as any).appStore?.GetIconURLForApp(1), collectionStore.x, SteamClient.Apps.RegisterForAppDetails(1, f)];\n`);
  const names = async () => lines((await check(dir)).sections.Unsupported).filter((l) => /Store|AppDetails/.test(l)).map((l) => l.replace(/ \(.*?\)/, ""));
  const none = "appStore: not there without permission steam.apps.read";
  assert.deepEqual(await names(), [none, none, "collectionStore: not there without permission steam.apps.read"]);
  const file = join(dir, "manifest.json");
  const manifest = JSON.parse(readFileSync(file, "utf8"));
  writeFileSync(file, JSON.stringify({ ...manifest, permissions: [...(manifest.permissions ?? []), "steam.apps.read"] }));
  assert.deepEqual(await names(), ["appStore.GetIconURLForApp: not in the stand-in's appStore", "collectionStore.x: not in the stand-in's collectionStore"]);
});

test("one stylesheet over 256 KiB: ui.styles is refused whole, as hostd refuses it", async () => {
  const dir = fork((s) => s.replace('import "./look.css";', 'import "./look.css";\nimport "./big.css";'));
  writeFileSync(join(dir, "src/big.css"), ".big { color: red }\n".repeat(15_000));
  const r = await check(dir);
  const dropped = lines(r.sections["Dropped by hostd's checks"]);
  assert.deepEqual(dropped.filter((l) => /^(ui\.styles|stylesheet)/.test(l)), ["ui.styles: refused (EQUOTA): invalid params for `ui.styles`: at most 64 sheets of at most 256 KiB each, so none applies"]);
});

test("hostd's end-to-end Decky fork: nothing to look at, and exit code 0", async () => {
  const dir = copy(at("../../../crates/bathys-hostd/tests/fixtures/e2e/decky"));
  const r = await check(dir);
  assert.match(format(r), /^Device Test Plugin 1\.0\.0: nothing to look at\nIt drew without its Python backend/);
  assert.equal(await main([dir, "--no-build", "--json"]), 0);
});

test("usage: one directory", async () => {
  assert.equal(await main([]), 2);
  assert.equal(await main(["a", "b"]), 2);
  assert.equal(await main([".", "--appid", "1"]), 2);
  assert.equal(await main(["/nonexistent"]), 2);
});
