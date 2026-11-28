// SPDX-License-Identifier: GPL-2.0-or-later
// Bundles test/unit/*.test.ts into .test-out/unit-*.test.mjs, test/browser/*.test.ts into
// .test-out/browser-*.test.mjs (Playwright drives dist/ against the fake hostd) and the fake
// hostd's command line into .test-out/fake-hostd-cli.mjs. Playwright (installed globally) and
// ajv (root node_modules) are loaded at run time with require.
import { readdirSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const out = join(root, ".test-out");
rmSync(out, { recursive: true, force: true });

const entries = {};
for (const [dir, prefix] of [
  ["test/unit", "unit"],
  ["test/browser", "browser"],
]) {
  for (const f of readdirSync(join(root, dir))) {
    if (/\.test\.ts$/.test(f)) entries[`${prefix}-${f.replace(/\.test\.ts$/, "")}.test`] = join(root, dir, f);
  }
}
entries["fake-hostd-cli"] = join(root, "test/fake-hostd/cli.ts");

await build({
  entryPoints: entries,
  outdir: out,
  outExtension: { ".js": ".mjs" },
  bundle: true,
  format: "esm",
  platform: "node",
  target: "node22",
  external: ["playwright", "ajv", "ajv/*", "esbuild"],
  banner: {
    js: "// SPDX-License-Identifier: GPL-2.0-or-later\nimport { createRequire as __bsCreateRequire } from 'node:module'; const require = __bsCreateRequire(import.meta.url);",
  },
  logLevel: "warning",
});
console.log(`built ${Object.keys(entries).length} files into .test-out/`);
