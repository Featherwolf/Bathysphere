// SPDX-License-Identifier: GPL-2.0-or-later
// Bundles test/browser/*.test.ts into .test-out/browser-*.test.mjs for `node --test`; they inject dist/shim-store.js
// into Chromium over CDP the way hostd does.
import { readdirSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const out = join(root, ".test-out");
rmSync(out, { recursive: true, force: true });
const entries = {};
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
