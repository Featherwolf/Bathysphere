// SPDX-License-Identifier: GPL-2.0-or-later
// Builds dist/shim-l3.js, the classic-script bundle hostd evaluates in Steam's SharedJSContext
// after shim.js (SPEC §7.3), and dist/shim-l3.meta.json (placeholders, size, SHA-256).
//
// esbuild bundles src/entry.ts (with @bathysphere/renderer) as an IIFE assigned to a variable; the
// build wraps it in a function taking the nonce and the boot object, so the whole file is one
// expression statement and nothing is declared on window:
//
//   (function (nonce, boot) {
//   "use strict";
//   var __bathysL3Module = (() => { ... })();
//   return __bathysL3Module.start(nonce, boot);
//   })("__BATHYS_SHIM_NONCE__", "__BATHYS_L3_BOOT__")
//
// hostd (crates/bathys-hostd src/steam/cdp.rs l3_source) replaces the quoted nonce placeholder
// with the nonce as a JSON string and the quoted boot placeholder with the boot object as JSON
// (`{clstamp, bundler, pack}`), each exactly once; the binding-name placeholder is optional for
// hostd and this bundle has none (shim-l3 never needs the binding: it talks through the shim's
// port). Unreplaced placeholders make the bundle evaluate to an inert status.
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import vm from "node:vm";
import { build } from "esbuild";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const dist = join(root, "dist");
const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
export const PLACEHOLDER_NONCE = "__BATHYS_SHIM_NONCE__";
export const PLACEHOLDER_BOOT = "__BATHYS_L3_BOOT__";
const PLACEHOLDER_BINDING = "__BATHYS_SHIM_BINDING__";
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
for (const p of [PLACEHOLDER_NONCE, PLACEHOLDER_BOOT, PLACEHOLDER_BINDING]) {
  if (inner.includes(p)) throw new Error(`placeholder ${p} occurs inside the bundle body`);
}
if (/sourceMappingURL/.test(inner)) throw new Error("bundle must not reference a source map");

const header = [
  "// SPDX-License-Identifier: GPL-2.0-or-later",
  `// @bathysphere/shim-l3 ${pkg.version}: Bathysphere's L3 points and in-Steam renderer (SPEC 7.3).`,
  "// Copyright (c) 2026 Featherwolf. Contains code adapted from EnhancedGV (BSD-3-Clause) and",
  "// @bathysphere/renderer (MIT); see NOTICE. hostd replaces the two placeholders at the end.",
].join("\n");
const text = `${header}\n(function (nonce, boot) {\n"use strict";\n${inner}\nreturn ${GLOBAL}.start(nonce, boot);\n})(${JSON.stringify(PLACEHOLDER_NONCE)}, ${JSON.stringify(PLACEHOLDER_BOOT)})\n`;

const count = (s, p) => s.split(p).length - 1;
for (const p of [`"${PLACEHOLDER_NONCE}"`, `"${PLACEHOLDER_BOOT}"`]) {
  if (count(text, p) !== 1) throw new Error(`${p} must occur exactly once in shim-l3.js`);
}
if (count(text, PLACEHOLDER_BINDING) !== 0) throw new Error("shim-l3.js must not carry the binding placeholder");
// It compiles as a classic script, as is and the way hostd embeds the values, with the
// injector's suffix appended.
const sample = text
  .replace(`"${PLACEHOLDER_NONCE}"`, JSON.stringify("a".repeat(64)))
  .replace(`"${PLACEHOLDER_BOOT}"`, JSON.stringify({ clstamp: "1", bundler: "vite", pack: { schema: "x" } }));
for (const t of [text, sample]) new vm.Script(`${t}\n;var {} = ((() => {})(), {});\n//# sourceURL=bathysphere://inject/shim-l3`, { filename: "shim-l3.js" });

mkdirSync(dist, { recursive: true });
const sha256 = createHash("sha256").update(text).digest("hex");
const meta = {
  schema: "bathysphere.shim-bundle/1",
  name: pkg.name,
  version: pkg.version,
  file: "shim-l3.js",
  bytes: Buffer.byteLength(text),
  sha256,
  placeholders: { nonce: `"${PLACEHOLDER_NONCE}"`, boot: `"${PLACEHOLDER_BOOT}"` },
  boot: "{clstamp, bundler, pack}: pack is a bathysphere.l3-anchors/1 pack (or a list of them)",
  evaluatesTo: "a status string",
};
for (const [name, data] of [["shim-l3.js", text], ["shim-l3.meta.json", `${JSON.stringify(meta, null, 2)}\n`]]) {
  const to = join(dist, name);
  writeFileSync(`${to}.${process.pid}.tmp`, data);
  renameSync(`${to}.${process.pid}.tmp`, to);
}
console.log(`dist/shim-l3.js: ${meta.bytes} bytes, sha256 ${sha256}`);
