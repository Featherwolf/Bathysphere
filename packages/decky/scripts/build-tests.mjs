// SPDX-License-Identifier: MIT
// Bundles test/*.test.ts into .test-out/*.test.mjs for `node --test`, with production React and
// src/scheduler.ts as `scheduler`, as `bathys-plugin build --decky` bundles them.
import { readdirSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const out = join(root, ".test-out");
rmSync(out, { recursive: true, force: true });
await build({
  entryPoints: readdirSync(join(root, "test"))
    .filter((f) => f.endsWith(".test.ts"))
    .map((f) => join(root, "test", f)),
  outdir: out,
  outExtension: { ".js": ".mjs" },
  bundle: true,
  format: "esm",
  platform: "node",
  target: "node22",
  external: ["ajv"],
  define: { "process.env.NODE_ENV": '"production"' },
  plugins: [{ name: "scheduler", setup: (b) => b.onResolve({ filter: /^scheduler$/ }, () => ({ path: join(root, "src", "scheduler.ts") })) }],
  banner: { js: "// SPDX-License-Identifier: MIT" },
  logLevel: "warning",
});
