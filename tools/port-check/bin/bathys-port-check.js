#!/usr/bin/env node
// SPDX-License-Identifier: GPL-2.0-or-later
// The launcher (npm links a bin only when its file exists, and dist/ is built by `npm run build`).
import { existsSync } from "node:fs";

const cli = new URL("../dist/cli.js", import.meta.url);
if (!existsSync(cli)) {
  console.error("bathys-port-check is not built yet: npm run build -w tools/port-check");
  process.exit(2);
}
const { main } = await import(cli.href);
process.exit(await main(process.argv.slice(2)));
