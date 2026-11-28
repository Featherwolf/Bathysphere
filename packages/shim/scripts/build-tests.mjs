// SPDX-License-Identifier: GPL-2.0-or-later
// Bundles test/*.test.ts into .test-out/unit-*.test.mjs and test/browser/*.test.ts into
// .test-out/browser-*.test.mjs for `node --test`, the fake SharedJSContext page script
// (test/browser/fake-page.ts) into .test-out/fake-page.js, and a test build of the shim into
// .test-out/shim.js. The shipped plugin-callable list is empty for goal 1, so both the unit tests
// (which bundle the shim's sources) and the test bundle the browser tests inject use
// test/plugin-callable.fixture.json instead, to exercise shim.call and shim.store; lists.test.ts
// checks the shipped list itself.
import { execFileSync } from "node:child_process";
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

const fixture = join(root, "test/plugin-callable.fixture.json");
const testCallable = {
  name: "test-plugin-callable",
  setup(b) {
    b.onResolve({ filter: /^\.\/plugin-callable\.json$/ }, (a) =>
      a.importer.startsWith(join(root, "src")) ? { path: fixture } : undefined,
    );
  },
};

await build({
  entryPoints: entries,
  plugins: [testCallable],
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
execFileSync(process.execPath, [join(root, "scripts/build.mjs"), "--callable", fixture, "--out", out], { stdio: "inherit" });
console.log(`built ${Object.keys(entries).length} test files, the fake page and the test shim into .test-out/`);
