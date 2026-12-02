// SPDX-License-Identifier: MIT
// Builds dist/: esbuild transpiles every src/**/*.ts (one ES module per source, typescript stays an
// import), the compatibility runtime (src/runtime/, the TypeScript bathys-codemod copies into converted
// plugins) is copied as source, and tsc emits the .d.ts files. Output is staged in a temporary directory
// and moved into dist/ file by file, so a test importing the package while it rebuilds never sees a
// half-written file.
import { spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, relative, sep } from "node:path";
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
const isRuntime = (f) => relative(src, f).split(sep)[0] === "runtime";
const entryPoints = files.filter((f) => f.endsWith(".ts") && !f.endsWith(".d.ts") && !isRuntime(f));
const runtime = files.filter((f) => isRuntime(f) && f.endsWith(".ts"));
const data = files.filter((f) => f.endsWith(".json"));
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
  for (const a of [...runtime, ...data]) {
    const to = join(tmp, relative(src, a));
    mkdirSync(dirname(to), { recursive: true });
    copyFileSync(a, to);
  }
  // The plugin-callable list hostd compiles in, as bathys-proto exports it (schemas/gen/proto-tables.json
  // `pluginCallable`), read by src/callable.ts. Outside the repository an existing dist copy is kept.
  const tables = join(root, "..", "..", "schemas", "gen", "proto-tables.json");
  const callableOut = join(tmp, "data", "plugin-callable.json");
  mkdirSync(dirname(callableOut), { recursive: true });
  if (existsSync(tables)) {
    const list = JSON.parse(readFileSync(tables, "utf8")).pluginCallable;
    if (!list || list.schema !== "bathysphere.plugin-callable/1") throw new Error(`${tables} has no pluginCallable list`);
    writeFileSync(callableOut, `${JSON.stringify(list, null, 2)}\n`);
  } else if (existsSync(join(dist, "data", "plugin-callable.json"))) {
    copyFileSync(join(dist, "data", "plugin-callable.json"), callableOut);
  } else throw new Error("schemas/gen/proto-tables.json not found: cannot write dist/data/plugin-callable.json");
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
    if (!rel.startsWith(`runtime${sep}`) && (rel.endsWith(".js") || rel.endsWith(".ts"))) {
      const bang = text.startsWith("#!") ? text.slice(0, text.indexOf("\n") + 1) : "";
      const body = text.slice(bang.length);
      if (!body.startsWith(SPDX)) text = `${bang}${SPDX}\n${body}`;
    }
    writeFileSync(staged, text);
    renameSync(staged, to);
  }
  chmodSync(join(dist, "cli.js"), 0o755);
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
