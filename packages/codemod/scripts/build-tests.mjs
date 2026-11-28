// SPDX-License-Identifier: MIT
// Bundles test/*.test.ts into .test-out/*.test.mjs for `node --test`. The package itself
// (@bathysphere/codemod), the SDK, fake-host and typescript stay external, so the tests run the
// built dist/ through the package's own "exports".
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

await build({
  entryPoints,
  outdir: out,
  outExtension: { ".js": ".mjs" },
  bundle: true,
  format: "esm",
  platform: "node",
  target: "node22",
  external: ["@bathysphere/codemod", "@bathysphere/fake-host", "@bathysphere/plugin-cli", "@bathysphere/sdk", "@bathysphere/sdk/*", "typescript", "esbuild"],
  banner: { js: "// SPDX-License-Identifier: MIT" },
  logLevel: "warning",
});

console.log(`built ${entryPoints.length} test files into .test-out/`);
