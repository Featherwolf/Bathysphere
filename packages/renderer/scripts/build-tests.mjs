// SPDX-License-Identifier: MIT
// Bundles test/*.test.ts into .test-out/unit-*.test.mjs and test/browser/*.test.ts into
// .test-out/browser-*.test.mjs for `node --test`. Unit tests bundle the renderer's sources (the
// headless renderer); browser tests drive dist/ in Chromium through Playwright.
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
  loader: { ".css": "text" },
  external: ["playwright", "esbuild"],
  banner: { js: "// SPDX-License-Identifier: MIT\nimport { createRequire as __bsCreateRequire } from 'node:module'; const require = __bsCreateRequire(import.meta.url);" },
  logLevel: "warning",
});
// The page harness for Playwright (runs in the browser, imports /dist/index.js at run time).
await build({
  entryPoints: [join(root, "test/browser/harness.ts")],
  outfile: join(out, "harness.js"),
  bundle: true,
  format: "esm",
  platform: "browser",
  target: "es2022",
  banner: { js: "// SPDX-License-Identifier: MIT" },
  logLevel: "warning",
});
console.log(`built ${Object.keys(entries).length} test files and the browser harness into .test-out/`);
