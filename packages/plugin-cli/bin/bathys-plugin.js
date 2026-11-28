#!/usr/bin/env node
// SPDX-License-Identifier: MIT
// The `bathys-plugin` command: runs dist/cli.js.
//
// In a Bathysphere source checkout right after `npm ci`, nothing is built yet. npm only links a
// bin whose file exists, so this launcher (not dist/cli.js) is the bin, and on that first run it
// builds the CLI and the workspace packages it needs (@bathysphere/sdk, renderer, fake-host), in
// that order, then carries on with the command. An installed package always has dist/.
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const pkg = join(dirname(fileURLToPath(import.meta.url)), "..");
const packages = join(pkg, "..");
const cli = join(pkg, "dist", "cli.js");
/** Workspace directories under packages/ and the file that shows each is built, in build order. */
const CHAIN = [
  ["sdk", "dist/index.js"],
  ["renderer", "dist/index.js"],
  ["fake-host", "dist/index.js"],
  ["plugin-cli", "dist/cli.js"],
];

function fail(msg) {
  process.stderr.write(`bathys-plugin: ${msg}\n`);
  process.exit(1);
}

if (!existsSync(cli)) {
  const checkout = existsSync(join(pkg, "src", "cli.ts")) && CHAIN.every(([dir]) => existsSync(join(packages, dir, "scripts", "build.mjs")));
  if (!checkout) fail(`${cli} is missing; reinstall @bathysphere/plugin-cli`);
  const todo = CHAIN.filter(([dir, marker]) => !existsSync(join(packages, dir, marker)));
  process.stderr.write(`bathys-plugin: not built in this checkout yet; building ${todo.map(([d]) => `@bathysphere/${d}`).join(", ")} first (once; the CLI needs cargo with the wasm32-wasip1 target)\n`);
  for (const [dir, marker] of todo) {
    // The build's own output goes to stderr, so `--json` output on stdout stays clean.
    const r = spawnSync(process.execPath, [join(packages, dir, "scripts", "build.mjs")], { cwd: join(packages, dir), stdio: ["ignore", 2, 2] });
    if (r.status !== 0 || !existsSync(join(packages, dir, marker))) fail(`building @bathysphere/${dir} failed (see above); fix it and run \`npm run build -w @bathysphere/${dir}\` from the repository root`);
  }
}

const { run } = await import(pathToFileURL(cli).href);
await run(process.argv.slice(2));
