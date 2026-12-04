// SPDX-License-Identifier: GPL-2.0-or-later
// Bundles test/*.test.ts into .test-out/unit-*.test.mjs and test/browser/*.test.ts into
// .test-out/browser-*.test.mjs for `node --test`, and the fake Steam pages
// (test/browser/fake/*.ts, with real React 19.1.1) into .test-out/fake-*.js. Unit tests bundle
// shim-l3's sources; browser tests inject dist/shim.js (packages/shim) and dist/shim-l3.js into
// Chromium over CDP the way hostd does.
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
  loader: { ".css": "text" },
  banner: { js: "// SPDX-License-Identifier: GPL-2.0-or-later\nimport { createRequire as __bsCreateRequire } from 'node:module'; const require = __bsCreateRequire(import.meta.url);" },
  logLevel: "warning",
});
for (const f of readdirSync(join(root, "test/browser/fake"))) {
  if (!/^(steam|vite-[a-z]+)\.ts$/.test(f)) continue;
  await build({
    entryPoints: [join(root, "test/browser/fake", f)],
    outfile: join(out, `fake-${f.replace(/\.ts$/, ".js")}`),
    bundle: true,
    format: "iife",
    platform: "browser",
    target: "es2022",
    define: { "process.env.NODE_ENV": '"production"' },
    banner: { js: "// SPDX-License-Identifier: GPL-2.0-or-later" },
    logLevel: "warning",
  });
}
// The in-page probe: shim-l3's own pieces on window.__probe, for running them in a page (the
// resolver over the real steamui CSS in a blank page, the slot's hit test on the fake page).
await build({
  entryPoints: [join(root, "test/browser/probe.ts")],
  outfile: join(out, "probe.js"),
  bundle: true,
  format: "iife",
  platform: "browser",
  target: "es2022",
  banner: { js: "// SPDX-License-Identifier: GPL-2.0-or-later" },
  logLevel: "warning",
});
console.log(`built ${Object.keys(entries).length} test files and the fake pages into .test-out/`);
