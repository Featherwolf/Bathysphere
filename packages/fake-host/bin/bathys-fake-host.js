#!/usr/bin/env node
// SPDX-License-Identifier: MIT
// The `bathys-fake-host` command: runs dist/dev/cli.js.
//
// In a Bathysphere source checkout right after `npm ci`, nothing is built yet. npm only links a
// bin whose file exists, so this launcher (not dist/dev/cli.js) is the bin: it builds
// @bathysphere/sdk and this package when they are missing or their sources changed after their
// last build, then carries on. An installed package always has dist/ and no src/.
import { spawnSync } from "node:child_process";
import { existsSync, readdirSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const pkg = join(dirname(fileURLToPath(import.meta.url)), "..");
const packages = join(pkg, "..");
const cli = join(pkg, "dist", "dev", "cli.js");
const CHAIN = [
  ["sdk", "dist/index.js"],
  ["fake-host", "dist/dev/cli.js"],
];

function fail(msg) {
  process.stderr.write(`bathys-fake-host: ${msg}\n`);
  process.exit(1);
}

/** Newest modification time of the files under `dir` (0 when there is none). */
function newest(dir) {
  let t = 0;
  if (!existsSync(dir)) return t;
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    t = Math.max(t, e.isDirectory() ? newest(p) : statSync(p).mtimeMs);
  }
  return t;
}

// In a source checkout, build what is missing, and rebuild a package whose src/ (or build script)
// changed after its dist/ was built, so the command never runs stale code. An installed package
// has no src/ and is used as it is.
const checkout = existsSync(join(pkg, "src", "dev", "cli.ts")) && CHAIN.every(([dir]) => existsSync(join(packages, dir, "scripts", "build.mjs")));
if (!checkout && !existsSync(cli)) fail(`${cli} is missing; reinstall @bathysphere/fake-host`);
if (checkout) {
  const todo = [];
  for (const [dir, marker] of CHAIN) {
    const m = join(packages, dir, marker);
    const why = !existsSync(m) ? "not built yet" : Math.max(newest(join(packages, dir, "src")), statSync(join(packages, dir, "scripts", "build.mjs")).mtimeMs) > statSync(m).mtimeMs ? "sources changed since its last build" : todo.length > 0 ? "a package it uses was rebuilt" : undefined;
    if (why) todo.push([dir, marker, why]);
  }
  if (todo.length > 0) process.stderr.write(`bathys-fake-host: building ${todo.map(([d, , why]) => `@bathysphere/${d} (${why})`).join(", ")} first\n`);
  for (const [dir, marker] of todo) {
    // The build's own output goes to stderr, so `--json` output on stdout stays clean.
    const r = spawnSync(process.execPath, [join(packages, dir, "scripts", "build.mjs")], { cwd: join(packages, dir), stdio: ["ignore", 2, 2] });
    if (r.status !== 0 || !existsSync(join(packages, dir, marker))) fail(`building @bathysphere/${dir} failed (see above); fix it and run \`npm run build -w @bathysphere/${dir}\` from the repository root`);
  }
}

// dist/dev/cli.js runs its command when imported.
await import(pathToFileURL(cli).href);
