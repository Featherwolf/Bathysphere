// SPDX-License-Identifier: GPL-2.0-or-later
// Bundles test/*.test.ts into .test-out/unit-*.test.mjs and test/browser/*.test.ts into
// .test-out/browser-*.test.mjs for `node --test`, and the fake SharedJSContext page script
// (test/browser/fake-page.ts) into .test-out/fake-page.js. Unit tests bundle the shim's sources;
// browser tests inject dist/shim.js into Chromium over CDP.
import { readdirSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const out = join(root, ".test-out");
rmSync(out, { recursive: true, force: true });

const entries = {};
for (const f of readdirSync(join(root, "test"))) {
  if (/\.test\.ts$/.test(f)) entries[`unit-${f.replace(/\.test\.ts$/, "")}.test`] = join(root, "test", f);
}
for (const f of readdirSync(join(root, "test/browser"))) {
  if (/\.test\.ts$/.test(f)) entries[`browser-${f.replace(/\.test\.ts$/, "")}.test`] = join(root, "test/browser", f);
}

await build({
  entryPoints: entries,
  outdir: out,
  outExtension: { ".js": ".mjs" },
  bundle: true,
  format: "esm",
  platform: "node",
  target: "node22",
  external: ["playwright"],
  banner: { js: "// SPDX-License-Identifier: GPL-2.0-or-later\nimport { createRequire as __bsCreateRequire } from 'node:module'; const require = __bsCreateRequire(import.meta.url);" },
  logLevel: "warning",
});
await build({
  entryPoints: [join(root, "test/browser/fake-page.ts")],
  outfile: join(out, "fake-page.js"),
  bundle: true,
  format: "iife",
  platform: "browser",
  target: "es2022",
  banner: { js: "// SPDX-License-Identifier: GPL-2.0-or-later" },
  logLevel: "warning",
});
console.log(`built ${Object.keys(entries).length} test files and the fake page into .test-out/`);
