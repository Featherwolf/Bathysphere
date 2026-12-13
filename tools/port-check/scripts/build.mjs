// SPDX-License-Identifier: GPL-2.0-or-later
// Bundles src/cli.ts for Node and src/page.ts, the page the paint budget runs in, into dist/.
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const at = (p) => fileURLToPath(new URL(`../${p}`, import.meta.url));
const common = { bundle: true, logLevel: "warning", banner: { js: "// SPDX-License-Identifier: GPL-2.0-or-later" } };
await build({ ...common, entryPoints: [at("src/cli.ts")], outfile: at("dist/cli.js"), platform: "node", format: "esm", target: "node22", packages: "external" });
await build({ ...common, entryPoints: [at("src/page.ts")], outfile: at("dist/page.js"), platform: "browser", format: "iife", target: "chrome120" });
