// SPDX-License-Identifier: GPL-2.0-or-later
// Builds dist/shim.js, the classic-script bundle hostd injects into Steam's SharedJSContext over
// CDP (SPEC §7.1), and dist/shim.meta.json (placeholders, size, SHA-256).
//
// esbuild bundles src/entry.ts as an IIFE whose result is assigned to a variable; the build wraps
// it in a function that takes the binding name and nonce, so the whole file is one expression
// statement evaluating to the shim's handler object ({receive(m), l3port(), l3State(), stop()}), and
// nothing is declared on window:
//
//   (function (binding, nonce) {
//   "use strict";
//   var __bathysShimModule = (() => { ... })();
//   return __bathysShimModule.start(binding, nonce);
//   })("__BATHYS_SHIM_BINDING__", "__BATHYS_SHIM_NONCE__")
//
// hostd replaces the two placeholders (each occurs exactly once; the build checks it) with
// `b` + 32 hex and 64 hex. Unreplaced placeholders make the bundle evaluate to an inert handler.
//
// `--callable FILE --out DIR` builds a test bundle into DIR with FILE in place of
// src/plugin-callable.json (the shipped list is empty for goal 1; the browser tests need entries to
// exercise shim.call and shim.store). The release builds dist/ with the shipped list only.
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import vm from "node:vm";
import { build } from "esbuild";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const arg = (name) => {
  const i = process.argv.indexOf(name);
  return i > 0 ? process.argv[i + 1] : undefined;
};
const callable = arg("--callable");
const dist = arg("--out") ? resolve(arg("--out")) : join(root, "dist");
if ((callable === undefined) !== (arg("--out") === undefined)) throw new Error("--callable and --out go together");
// The test bundle's allowlist replaces src/plugin-callable.json.
const callablePlugin = {
  name: "test-plugin-callable",
  setup(b) {
    b.onResolve({ filter: /^\.\/plugin-callable\.json$/ }, () => ({ path: resolve(callable) }));
  },
};
const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
export const PLACEHOLDER_BINDING = "__BATHYS_SHIM_BINDING__";
export const PLACEHOLDER_NONCE = "__BATHYS_SHIM_NONCE__";
const GLOBAL = "__bathysShimModule";

const r = await build({
  entryPoints: [join(root, "src/entry.ts")],
  plugins: callable ? [callablePlugin] : [],
  bundle: true,
  write: false,
  format: "iife",
  globalName: GLOBAL,
  platform: "browser",
  target: "es2022",
  charset: "utf8",
  legalComments: "none",
  logLevel: "warning",
});
// esbuild may start the IIFE with its own "use strict" directive; the wrapper has one.
const inner = r.outputFiles[0].text.trimEnd().replace(/^"use strict";\n/, "");
if (!inner.startsWith(`var ${GLOBAL} = `)) throw new Error("unexpected esbuild IIFE shape");
for (const p of [PLACEHOLDER_BINDING, PLACEHOLDER_NONCE]) {
  if (inner.includes(p)) throw new Error(`placeholder ${p} occurs inside the bundle body`);
}
if (/sourceMappingURL/.test(inner)) throw new Error("bundle must not reference a source map");

const header = [
  "// SPDX-License-Identifier: GPL-2.0-or-later",
  `// @bathysphere/shim ${pkg.version}: Bathysphere's L2 shim for Steam's SharedJSContext (SPEC 7).`,
  "// Copyright (c) 2026 Featherwolf. Contains code adapted from EnhancedGV (BSD-3-Clause); see NOTICE.",
  "// hostd replaces the two placeholders at the end with the injection's binding name and nonce.",
].join("\n");
const text = `${header}\n(function (binding, nonce) {\n"use strict";\n${inner}\nreturn ${GLOBAL}.start(binding, nonce);\n})(${JSON.stringify(PLACEHOLDER_BINDING)}, ${JSON.stringify(PLACEHOLDER_NONCE)})\n`;

const count = (s, p) => s.split(p).length - 1;
if (count(text, PLACEHOLDER_BINDING) !== 1 || count(text, PLACEHOLDER_NONCE) !== 1) {
  throw new Error("each placeholder must occur exactly once in shim.js");
}
// It must compile as a classic script (not a module) with the injector's suffix appended.
new vm.Script(`${text}\n;var {} = ((() => {})(), {});\n//# sourceURL=bathysphere://inject/shim`, { filename: "shim.js" });

mkdirSync(dist, { recursive: true });
const sha256 = createHash("sha256").update(text).digest("hex");
const meta = {
  schema: "bathysphere.shim-bundle/1",
  name: pkg.name,
  version: pkg.version,
  file: "shim.js",
  bytes: Buffer.byteLength(text),
  sha256,
  placeholders: { binding: PLACEHOLDER_BINDING, nonce: PLACEHOLDER_NONCE },
  evaluatesTo: "handler object {receive(m), l3port(), l3State(), stop()}",
  receiveFunction: "function(m){this.receive(m)}",
  l3StartFunction: "function(start, boot){return start(this.l3port(), boot)}",
  stopFunction: "function(){this.stop()}",
};
for (const [name, data] of [["shim.js", text], ["shim.meta.json", `${JSON.stringify(meta, null, 2)}\n`]]) {
  const to = join(dist, name);
  writeFileSync(`${to}.${process.pid}.tmp`, data);
  renameSync(`${to}.${process.pid}.tmp`, to);
}
console.log(`${callable ? `${dist}/shim.js (test allowlist ${callable})` : "dist/shim.js"}: ${meta.bytes} bytes, sha256 ${sha256}`);
