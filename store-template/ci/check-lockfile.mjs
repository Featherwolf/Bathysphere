#!/usr/bin/env node
// SPDX-License-Identifier: GPL-2.0-or-later
//
// check-lockfile.mjs <source dir> <registry url>
//
// Before `npm ci` runs (with network, scripts off), make sure it can only install what the
// lockfile pins from the public registry: package.json and package-lock.json (or
// npm-shrinkwrap.json) are regular files, lockfileVersion is 2 or 3, and every installed package
// is a registry tarball under <registry url> with an sha512 integrity, or a link to a directory
// inside the repository (npm workspaces, whose own folders are listed too). git, file, http and
// other-registry dependencies are refused; tools/review reports the same things as findings, this
// makes them hard errors.
// Exit 0 ok, 1 refused.

import fs from "node:fs";
import path from "node:path";

const [dir, registry] = process.argv.slice(2);
if (!dir || !registry) { process.stderr.write("usage: check-lockfile.mjs <dir> <registry>\n"); process.exit(2); }
const problems = [];
const regular = (p) => { try { const st = fs.lstatSync(p); return st.isFile(); } catch { return false; } };
const exists = (p) => { try { fs.lstatSync(p); return true; } catch { return false; } };

if (!regular(path.join(dir, "package.json"))) problems.push("package.json must be a regular file");
let lockName = null;
for (const n of ["npm-shrinkwrap.json", "package-lock.json"]) if (exists(path.join(dir, n))) { lockName = n; break; }
if (!lockName) problems.push("package.json without package-lock.json: commit the lockfile so `npm ci` installs pinned versions");
else if (!regular(path.join(dir, lockName))) problems.push(`${lockName} must be a regular file`);

if (!problems.length) {
  let lock;
  try { lock = JSON.parse(fs.readFileSync(path.join(dir, lockName), "utf8")); } catch { problems.push(`${lockName} is not valid JSON`); }
  if (lock) {
    if (lock.lockfileVersion !== 2 && lock.lockfileVersion !== 3) problems.push(`${lockName}: lockfileVersion must be 2 or 3 (npm 7 or newer)`);
    const pkgs = lock.packages && typeof lock.packages === "object" ? lock.packages : null;
    if (!pkgs) problems.push(`${lockName} has no "packages" map`);
    else {
      const root = path.resolve(dir);
      for (const [key, p] of Object.entries(pkgs)) {
        if (key === "") continue;
        const where = JSON.stringify(key).slice(0, 200);
        if (!p || typeof p !== "object") { problems.push(`${where}: not an object`); continue; }
        if (!key.startsWith("node_modules/") && !key.includes("/node_modules/")) {
          // A workspace package's own folder in this repository (npm workspaces).
          const target = path.resolve(root, key);
          if (!target.startsWith(root + path.sep)) problems.push(`${where}: a package folder outside the repository`);
          continue;
        }
        if (p.link === true) {
          const target = path.resolve(root, String(p.resolved ?? ""));
          if (typeof p.resolved !== "string" || !(target === root || target.startsWith(root + path.sep))) problems.push(`${where}: a link outside the repository`);
          continue;
        }
        if (p.inBundle === true) continue; // shipped inside its parent's tarball
        if (typeof p.resolved !== "string" || !p.resolved.startsWith(registry)) problems.push(`${where}: not resolved from ${registry} (git, file, http and other registries are refused)`);
        if (typeof p.integrity !== "string" || !/^sha512-[A-Za-z0-9+/=]+$/.test(p.integrity)) problems.push(`${where}: no sha512 integrity`);
      }
    }
  }
}

if (problems.length) {
  for (const m of problems.slice(0, 50)) process.stderr.write(`build refused: ${m}\n`);
  if (problems.length > 50) process.stderr.write(`build refused: ... and ${problems.length - 50} more\n`);
  process.exit(1);
}
