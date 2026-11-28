// SPDX-License-Identifier: MIT
// Writes test/fixtures/delivered/: every shared valid UI tree (schemas/fixtures/ui-trees/valid and
// sdk-generated) delivered as hostd would deliver it (test/deliver.ts), for renderers to test
// against and for bathys_proto::ui::validate_delivered to cross-check.
import { mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { build } from "esbuild";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const tmp = join(root, ".test-out", "gen-delivered.mjs");
await build({ entryPoints: [join(root, "test/deliver.ts")], outfile: tmp, bundle: true, format: "esm", platform: "node", target: "node22", logLevel: "warning" });
const { deliver } = await import(pathToFileURL(tmp).href);
const out = join(root, "test/fixtures/delivered");
rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });
const fixtures = join(root, "../../schemas/fixtures/ui-trees");
let n = 0;
for (const dir of ["valid", "sdk-generated"]) {
  for (const f of readdirSync(join(fixtures, dir)).filter((x) => x.endsWith(".json")).sort()) {
    const tree = deliver(JSON.parse(readFileSync(join(fixtures, dir, f), "utf8")));
    writeFileSync(join(out, `${dir}--${f}`), JSON.stringify(tree, null, 2) + "\n");
    n++;
  }
}
console.log(`wrote ${n} delivered trees to test/fixtures/delivered/`);
