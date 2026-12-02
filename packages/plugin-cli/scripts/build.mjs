// SPDX-License-Identifier: MIT
// Builds dist/:
// - esbuild transpiles every src/**/*.ts to an ES module (one file per source), tsc emits .d.ts,
//   and src/**/*.{js,css} (the dev page's browser files) are copied as they are;
// - cargo builds wasm/ (bathys-proto's manifest validator) for wasm32-wasip1 into
//   dist/bathys-proto.wasm (SPEC §3.2: validate runs the proto validator compiled to wasm);
// - schemas/manifest.schema.json is copied to dist/schemas/;
// - the plugin template is copied to dist/template/ from the repository's template/ (the build fails
//   without it, unless an earlier dist/template is there to keep).
// Output is staged in a temporary directory and moved into dist/ file by file with atomic
// renames, so a test run importing the package while it rebuilds never sees a half-written file.
//
// Without cargo (or the wasm32-wasip1 target) an existing dist/bathys-proto.wasm is kept; with
// none the build fails, because validation must not silently run without bathys-proto.
import { spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const repo = join(root, "..", "..");
const src = join(root, "src");
const dist = join(root, "dist");
const SPDX = "// SPDX-License-Identifier: MIT";

function walk(dir, skip = new Set()) {
  const out = [];
  for (const name of readdirSync(dir).sort()) {
    if (skip.has(name)) continue;
    const p = join(dir, name);
    if (statSync(p).isDirectory()) out.push(...walk(p, skip));
    else out.push(p);
  }
  return out;
}

const srcFiles = walk(src);
const entryPoints = srcFiles.filter((f) => f.endsWith(".ts") && !f.endsWith(".d.ts"));
// Plain browser assets (the dev page's client script and stylesheet) are copied as they are.
const assets = srcFiles.filter((f) => f.endsWith(".js") || f.endsWith(".css"));
const tmp = mkdtempSync(join(root, ".dist-tmp-"));

function cargoWasm(out) {
  const wasmDir = join(root, "wasm");
  const probe = spawnSync("cargo", ["--version"], { encoding: "utf8" });
  if (probe.status !== 0) return "cargo not found";
  const r = spawnSync(
    "cargo",
    ["build", "--release", "--lib", "--target", "wasm32-wasip1", "--manifest-path", join(wasmDir, "Cargo.toml"), "--target-dir", join(wasmDir, "target")],
    { stdio: ["ignore", "inherit", "inherit"] },
  );
  if (r.status !== 0) return `cargo build failed (exit ${r.status}); is the wasm32-wasip1 target installed? (rustup target add wasm32-wasip1)`;
  copyFileSync(join(wasmDir, "target", "wasm32-wasip1", "release", "bathys_plugin_validator.wasm"), out);
  return undefined;
}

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

  // bathys-proto as wasm.
  const wasmOut = join(tmp, "bathys-proto.wasm");
  const why = process.env.BATHYS_SKIP_WASM === "1" ? "BATHYS_SKIP_WASM=1" : cargoWasm(wasmOut);
  if (why) {
    const old = join(dist, "bathys-proto.wasm");
    if (!existsSync(old)) throw new Error(`cannot build dist/bathys-proto.wasm: ${why}`);
    console.warn(`warning: keeping the existing dist/bathys-proto.wasm (${why})`);
    copyFileSync(old, wasmOut);
  }

  // The manifest JSON Schema.
  const schema = join(repo, "schemas", "manifest.schema.json");
  mkdirSync(join(tmp, "schemas"), { recursive: true });
  if (existsSync(schema)) copyFileSync(schema, join(tmp, "schemas", "manifest.schema.json"));
  else if (existsSync(join(dist, "schemas", "manifest.schema.json"))) copyFileSync(join(dist, "schemas", "manifest.schema.json"), join(tmp, "schemas", "manifest.schema.json"));
  else throw new Error("schemas/manifest.schema.json not found");

  // The template: the repository's template/ (BSD-3-Clause, like the projects made from it). There is
  // no built-in copy to fall back to; outside the repository an existing dist/template is kept.
  const repoTemplate = join(repo, "template");
  let templateSrc = repoTemplate;
  if (!existsSync(repoTemplate)) {
    if (!existsSync(join(dist, "template", "template.json"))) throw new Error(`the plugin template is missing: ${repoTemplate} does not exist`);
    templateSrc = join(dist, "template");
    console.warn("warning: keeping the existing dist/template (no template/ in this checkout)");
  }
  const skip = new Set(["node_modules", "dist", ".bathys", ".git", ".test-out"]);
  for (const f of walk(templateSrc, skip)) {
    const to = join(tmp, "template", relative(templateSrc, f));
    mkdirSync(dirname(to), { recursive: true });
    copyFileSync(f, to);
  }
  writeFileSync(join(tmp, "template", ".source"), `${relative(repo, templateSrc)}\n`);

  const built = walk(tmp).map((f) => relative(tmp, f));
  const keep = new Set(built);
  for (const rel of built) {
    const to = join(dist, rel);
    mkdirSync(dirname(to), { recursive: true });
    const staged = `${to}.${process.pid}.tmp`;
    if (rel.endsWith(".js") && !rel.startsWith("template")) {
      let text = readFileSync(join(tmp, rel), "utf8");
      // The SPDX line goes first, after a hashbang line when there is one (the CLI).
      const bang = text.startsWith("#!") ? text.slice(0, text.indexOf("\n") + 1) : "";
      const body = text.slice(bang.length);
      if (!body.startsWith(SPDX)) text = `${bang}${SPDX}\n${body}`;
      writeFileSync(staged, text);
    } else if (rel.endsWith(".d.ts")) {
      const text = readFileSync(join(tmp, rel), "utf8");
      writeFileSync(staged, text.startsWith(SPDX) ? text : `${SPDX}\n${text}`);
    } else copyFileSync(join(tmp, rel), staged);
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
  console.log(`built ${built.length} files into dist/ (template from ${relative(repo, templateSrc)})`);
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
