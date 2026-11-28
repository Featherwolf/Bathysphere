#!/usr/bin/env node
// SPDX-License-Identifier: BSD-3-Clause
// Stand-in for `bathys-plugin pack` in the dry run (the real @bathysphere/plugin-cli is not on the
// registry the dry run can reach): `bathys-plugin pack` runs build.sh, which writes
// <id>-<version>.bpk deterministically, as the real command does.
import { execFileSync } from "node:child_process";
if (process.argv[2] !== "pack") { console.error("dry-run bathys-plugin: only `pack`"); process.exit(2); }
execFileSync("sh", ["build.sh"], { stdio: "inherit" });
