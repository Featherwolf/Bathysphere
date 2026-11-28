// SPDX-License-Identifier: MIT
// Builds dist/: esbuild transpiles every src/**/*.ts to an ES module (one file per source), plain
// src/**/*.js assets (the vm prelude) are copied as they are, and tsc emits the .d.ts files.
// Output is staged in a temporary directory and moved into dist/ file by file with atomic
// renames, so a test run importing the package while it rebuilds never sees a half-written file.
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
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

const files = walk(src);
const entryPoints = files.filter((f) => f.endsWith(".ts") && !f.endsWith(".d.ts"));
const assets = files.filter((f) => f.endsWith(".js") || f.endsWith(".html"));
const tmp = mkdtempSync(join(root, ".dist-tmp-"));

try {
  await build({
    entryPoints,
    outbase: src,
    outdir: tmp,
    bundle: false,
    format: "esm",
    platform: "node",
    target: "node22",
    charset: "utf8",
    logLevel: "warning",
  });
  for (const a of assets) {
    const to = join(tmp, relative(src, a));
    mkdirSync(dirname(to), { recursive: true });
    copyFileSync(a, to);
  }

  const tsc = spawnSync(
    process.execPath,
    [createRequire(import.meta.url).resolve("typescript/bin/tsc"), "-p", join(root, "tsconfig.build.json"), "--outDir", tmp],
    { stdio: "inherit" },
  );
  if (tsc.status !== 0) throw new Error(`tsc declaration build failed (exit ${tsc.status})`);

  const built = walk(tmp).map((f) => relative(tmp, f));
  const keep = new Set(built);
  for (const rel of built) {
    const to = join(dist, rel);
    mkdirSync(dirname(to), { recursive: true });
    const staged = `${to}.${process.pid}.tmp`;
    let text = readFileSync(join(tmp, rel), "utf8");
    if (rel.endsWith(".js") || rel.endsWith(".ts")) {
      // The SPDX line goes first, after a hashbang line when there is one (the CLI).
      const bang = text.startsWith("#!") ? text.slice(0, text.indexOf("\n") + 1) : "";
      const body = text.slice(bang.length);
      if (!body.startsWith(SPDX)) text = `${bang}${SPDX}\n${body}`;
    }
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
