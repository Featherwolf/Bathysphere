// SPDX-License-Identifier: MIT
// Builds dist/: esbuild transpiles every src/**/*.ts to an ES module (one file per source, so
// consumers' bundlers tree-shake), tsc emits the .d.ts files. Output is produced in a temporary
// directory and then moved into dist/ file by file with atomic renames, so packages importing the
// SDK while it rebuilds never see a half-written or missing dist/.
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";
import { build } from "esbuild";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const src = join(root, "src");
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

const entryPoints = walk(src).filter((f) => f.endsWith(".ts") && !f.endsWith(".d.ts"));
const tmp = mkdtempSync(join(root, ".dist-tmp-"));

try {
  await build({
    entryPoints,
    outbase: src,
    outdir: tmp,
    bundle: false,
    format: "esm",
    platform: "neutral",
    target: "es2022",
    charset: "utf8",
    banner: { js: SPDX },
    logLevel: "warning",
  });

  const tsc = spawnSync(
    process.execPath,
    [createRequire(import.meta.url).resolve("typescript/bin/tsc"), "-p", join(root, "tsconfig.build.json"), "--outDir", tmp],
    { stdio: "inherit" },
  );
  if (tsc.status !== 0) {
    throw new Error(`tsc declaration build failed (exit ${tsc.status})`);
  }

  const built = walk(tmp).map((f) => relative(tmp, f));
  const keep = new Set(built);
  for (const rel of built) {
    const to = join(dist, rel);
    mkdirSync(dirname(to), { recursive: true });
    const staged = `${to}.${process.pid}.tmp`;
    let text = readFileSync(join(tmp, rel), "utf8");
    if (!text.startsWith(SPDX)) text = `${SPDX}\n${text}`;
    writeFileSync(staged, text);
    renameSync(staged, to);
  }
  // Remove files of sources that no longer exist.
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
