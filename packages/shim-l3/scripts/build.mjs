// SPDX-License-Identifier: GPL-2.0-or-later
// Builds dist/shim-l3.js, the classic-script bundle hostd evaluates in Steam's SharedJSContext
// after shim.js (SPEC §7.3), and dist/shim-l3.meta.json (placeholders, size, SHA-256).
//
// esbuild bundles src/entry.ts (with @bathysphere/renderer) as an IIFE assigned to a variable; the
// build wraps it in a function that returns the entry's start function, so the whole file is one
// expression statement, nothing is declared on window, and nothing runs until hostd calls start:
//
//   (function () {
//   "use strict";
//   var __bathysL3Module = (() => { ... })();
//   return __bathysL3Module.start;
//   })()
//
// hostd (crates/bathys-hostd src/steam/cdp.rs load_l3) evaluates it with returnByValue false and
// starts it through the L2 shim's handler: Runtime.callFunctionOn on the handler with
// `function(start, boot){return start(this.l3port(), boot)}`, the start function's objectId and
// the boot object (`{clstamp, bundler, pack: [<anchor pack>, ...]}`) as a value. The bundle carries
// no placeholder: shim-l3 never needs the binding or the nonce, it talks through the shim's port.
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import vm from "node:vm";
import { build } from "esbuild";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const dist = join(root, "dist");
const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
const PLACEHOLDERS = ["__BATHYS_SHIM_NONCE__", "__BATHYS_L3_BOOT__", "__BATHYS_SHIM_BINDING__"];
const GLOBAL = "__bathysL3Module";

const r = await build({
  entryPoints: [join(root, "src/entry.ts")],
  bundle: true,
  write: false,
  format: "iife",
  globalName: GLOBAL,
  platform: "browser",
  target: "es2022",
  charset: "utf8",
  legalComments: "none",
  logLevel: "warning",
  loader: { ".css": "text" },
});
const inner = r.outputFiles[0].text.trimEnd().replace(/^"use strict";\n/, "");
if (!inner.startsWith(`var ${GLOBAL} = `)) throw new Error("unexpected esbuild IIFE shape");
for (const p of PLACEHOLDERS) {
  if (inner.includes(p)) throw new Error(`placeholder ${p} occurs inside the bundle body`);
}
if (/sourceMappingURL/.test(inner)) throw new Error("bundle must not reference a source map");

const header = [
  "// SPDX-License-Identifier: GPL-2.0-or-later",
  `// @bathysphere/shim-l3 ${pkg.version}: Bathysphere's L3 points and in-Steam renderer (SPEC 7.3).`,
  "// Copyright (c) 2026 Featherwolf. Contains code adapted from EnhancedGV (BSD-3-Clause) and",
  "// @bathysphere/renderer (MIT); see NOTICE. It evaluates to the start function hostd calls on the",
  "// L2 shim's handler: start(this.l3port(), boot).",
].join("\n");
const text = `${header}\n(function () {\n"use strict";\n${inner}\nreturn ${GLOBAL}.start;\n})()\n`;

for (const p of PLACEHOLDERS) {
  if (text.includes(p)) throw new Error(`shim-l3.js must not carry the placeholder ${p}`);
}
// It compiles as a classic script and evaluates to a function, without running anything else.
const fn = new vm.Script(text, { filename: "shim-l3.js" }).runInNewContext({});
if (typeof fn !== "function" || fn.length !== 2) throw new Error("shim-l3.js must evaluate to start(port, boot)");
const inert = fn(null, {});
if (inert?.status !== "inert: no port" || inert?.pack !== null) throw new Error("start without a port must be inert and take no pack");

mkdirSync(dist, { recursive: true });
const sha256 = createHash("sha256").update(text).digest("hex");
const meta = {
  schema: "bathysphere.shim-bundle/1",
  name: pkg.name,
  version: pkg.version,
  file: "shim-l3.js",
  bytes: Buffer.byteLength(text),
  sha256,
  placeholders: {},
  boot: "{clstamp, bundler, pack}: pack is a list of bathysphere.l3-anchors/1 packs (or one pack)",
  evaluatesTo: "the start function start(port, boot), which returns {status, pack}: a status string and the index in boot.pack of the pack shim-l3 took (null: none)",
  startFunction: "function(start, boot){return start(this.l3port(), boot)}",
};
for (const [name, data] of [["shim-l3.js", text], ["shim-l3.meta.json", `${JSON.stringify(meta, null, 2)}\n`]]) {
  const to = join(dist, name);
  writeFileSync(`${to}.${process.pid}.tmp`, data);
  renameSync(`${to}.${process.pid}.tmp`, to);
}
console.log(`dist/shim-l3.js: ${meta.bytes} bytes, sha256 ${sha256}`);
