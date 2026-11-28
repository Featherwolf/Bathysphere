// SPDX-License-Identifier: MIT
// Builds dist/: index.js and headless.js (ESM bundles; @bathysphere/sdk's validator is bundled in,
// so the package has no runtime dependencies), renderer.css, and the .d.ts files (tsc). Output is
// written to a temporary directory first and moved into dist/ with atomic renames.
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync, copyFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";
import { build } from "esbuild";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const dist = join(root, "dist");
const SPDX = "// SPDX-License-Identifier: MIT";

function walk(dir) {
  const out = [];
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) out.push(...walk(p));
    else out.push(p);
  }
  return out;
}

const tmp = mkdtempSync(join(root, ".dist-tmp-"));
try {
  const common = {
    bundle: true,
    format: "esm",
    platform: "neutral",
    target: "es2022",
    charset: "utf8",
    loader: { ".css": "text" },
    banner: { js: `${SPDX}\n// @bathysphere/renderer. Contains code adapted from EnhancedGV (BSD-3-Clause) and Project Nayuki's QR Code generator (MIT); see NOTICE.` },
    legalComments: "inline",
    logLevel: "warning",
    mainFields: ["module", "main"],
    conditions: ["import", "default"],
  };
  // Two self-contained bundles: the web UI loads index.js alone (CSP script-src 'self').
  await build({ ...common, entryPoints: [join(root, "src/index.ts")], outfile: join(tmp, "index.js") });
  await build({ ...common, entryPoints: [join(root, "src/headless.ts")], outfile: join(tmp, "headless.js") });
  copyFileSync(join(root, "src/renderer.css"), join(tmp, "renderer.css"));
  const tsc = spawnSync(process.execPath, [createRequire(import.meta.url).resolve("typescript/bin/tsc"), "-p", join(root, "tsconfig.build.json"), "--outDir", tmp], { stdio: "inherit" });
  if (tsc.status !== 0) throw new Error(`tsc declaration build failed (exit ${tsc.status})`);
  const built = walk(tmp).map((f) => relative(tmp, f));
  const keep = new Set(built);
  for (const rel of built) {
    const to = join(dist, rel);
    mkdirSync(dirname(to), { recursive: true });
    const staged = `${to}.${process.pid}.tmp`;
    let text = readFileSync(join(tmp, rel), "utf8");
    if (rel.endsWith(".d.ts") && !text.startsWith(SPDX)) text = `${SPDX}\n${text}`;
    writeFileSync(staged, text);
    renameSync(staged, to);
  }
  let stale = [];
  try {
    stale = walk(dist).filter((f) => !keep.has(relative(dist, f)));
  } catch {
    stale = [];
  }
  for (const f of stale) rmSync(f, { force: true });
  console.log(`built ${built.length} files into dist/`);
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
