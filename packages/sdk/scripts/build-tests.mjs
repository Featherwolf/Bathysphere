// SPDX-License-Identifier: MIT
// Bundles test/**/*.test.ts(x) into .test-out/*.test.mjs for `node --test`.
// `@bathysphere/sdk` (and its subpaths) and `../dist/...` stay external, so the tests exercise the
// built package in dist/ (through the package's own "exports" self-reference) rather than src/.
import { readdirSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const testDir = join(root, "test");
const out = join(root, ".test-out");

const entryPoints = readdirSync(testDir)
  .filter((f) => /\.test\.tsx?$/.test(f))
  .map((f) => join(testDir, f));

rmSync(out, { recursive: true, force: true });

/** Keeps imports of the built package external (resolved by Node at test time). */
const externalDist = {
  name: "external-dist",
  setup(b) {
    b.onResolve({ filter: /^\.\.\/dist\// }, (args) => ({ path: args.path, external: true }));
  },
};

await build({
  entryPoints,
  outdir: out,
  outExtension: { ".js": ".mjs" },
  bundle: true,
  format: "esm",
  platform: "node",
  target: "node22",
  jsx: "automatic",
  jsxImportSource: "@bathysphere/sdk",
  external: ["@bathysphere/sdk", "@bathysphere/sdk/*", "esbuild"],
  plugins: [externalDist],
  banner: { js: "// SPDX-License-Identifier: MIT" },
  logLevel: "warning",
});

console.log(`built ${entryPoints.length} test files into .test-out/`);
