#!/usr/bin/env node
// SPDX-License-Identifier: MIT
// The `bathys-codemod` command: runs dist/cli.js.
//
// In a Bathysphere source checkout right after `npm ci`, nothing is built yet. npm only links a
// bin whose file exists, so this launcher (not dist/cli.js) is the bin, and on that first run it
// builds @bathysphere/sdk and this package, then carries on. (`--check` also needs
// @bathysphere/plugin-cli, whose own launcher builds it when it is first used.) An installed
// package always has dist/.
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const pkg = join(dirname(fileURLToPath(import.meta.url)), "..");
const packages = join(pkg, "..");
const cli = join(pkg, "dist", "cli.js");
const CHAIN = [
  ["sdk", "dist/index.js"],
  ["codemod", "dist/cli.js"],
];

function fail(msg) {
  process.stderr.write(`bathys-codemod: ${msg}\n`);
  process.exit(1);
}

if (!existsSync(cli)) {
  const checkout = existsSync(join(pkg, "src", "cli.ts")) && CHAIN.every(([dir]) => existsSync(join(packages, dir, "scripts", "build.mjs")));
  if (!checkout) fail(`${cli} is missing; reinstall @bathysphere/codemod`);
  const todo = CHAIN.filter(([dir, marker]) => !existsSync(join(packages, dir, marker)));
  process.stderr.write(`bathys-codemod: not built in this checkout yet; building ${todo.map(([d]) => `@bathysphere/${d}`).join(", ")} first (once)\n`);
  for (const [dir, marker] of todo) {
    const r = spawnSync(process.execPath, [join(packages, dir, "scripts", "build.mjs")], { cwd: join(packages, dir), stdio: ["ignore", 2, 2] });
    if (r.status !== 0 || !existsSync(join(packages, dir, marker))) fail(`building @bathysphere/${dir} failed (see above); fix it and run \`npm run build -w @bathysphere/${dir}\` from the repository root`);
  }
}

// dist/cli.js runs its command when imported.
await import(pathToFileURL(cli).href);
