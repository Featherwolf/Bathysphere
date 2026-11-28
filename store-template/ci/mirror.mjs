#!/usr/bin/env node
// SPDX-License-Identifier: GPL-2.0-or-later
//
// mirror.mjs <catalog url> <dest dir>
//
// Download what a served catalog offers, the way a client walks it, into <dest dir> so that
// `bathys-catalog verify <dest dir> --root <pinned root>` can check the copy that users actually
// get (after a deploy to GitHub Pages or R2, and in dry-run.sh against `bathys-catalog serve`):
// metadata/N.root.json for N = 1, 2, ... until the first 404, timestamp.json, the snapshot, every
// role the snapshot lists, then every target those roles list. Nothing here is trusted: names are
// checked before they become paths, sizes are capped, and verification is bathys-catalog's job.

import fs from "node:fs";
import path from "node:path";

const MAX = 64 * 1024 * 1024;
const NAME = /^[A-Za-z0-9_+-][A-Za-z0-9._+-]*(\/[A-Za-z0-9_+-][A-Za-z0-9._+-]*)*$/;

async function get(url, optional = false) {
  for (let attempt = 1; ; attempt++) {
    const res = await fetch(url, { redirect: "error", headers: { "cache-control": "no-cache" } });
    if (optional && res.status === 404) return null;
    if (res.status >= 500 && attempt < 3) { await new Promise((r) => setTimeout(r, 1000 * attempt)); continue; }
    if (!res.ok) throw new Error(`GET ${url}: HTTP ${res.status}`);
    const len = Number(res.headers.get("content-length") ?? 0);
    if (len > MAX) throw new Error(`GET ${url}: larger than ${MAX} bytes`);
    const buf = Buffer.from(await res.arrayBuffer());
    if (buf.length > MAX) throw new Error(`GET ${url}: larger than ${MAX} bytes`);
    return buf;
  }
}

function save(dest, rel, buf) {
  if (!NAME.test(rel)) throw new Error(`refusing path ${JSON.stringify(rel).slice(0, 120)}`);
  const p = path.join(dest, rel);
  fs.mkdirSync(path.dirname(p), { recursive: true });
  fs.writeFileSync(p, buf);
}

async function main([base, dest]) {
  if (!base || !dest) { process.stderr.write("usage: mirror.mjs <catalog url> <dest dir>\n"); return 2; }
  if (!base.endsWith("/")) base += "/";
  const u = new URL(base);
  if (u.protocol !== "https:" && !(u.protocol === "http:" && ["127.0.0.1", "localhost", "[::1]"].includes(u.hostname))) {
    throw new Error("the catalog URL must be https:// (or http:// on loopback)");
  }
  fs.mkdirSync(dest, { recursive: true });
  let n = 0;
  for (let v = 1; v < 10000; v++) {
    const b = await get(`${base}metadata/${v}.root.json`, true);
    if (!b) break;
    save(dest, `metadata/${v}.root.json`, b);
    n++;
  }
  if (!n) throw new Error("no metadata/1.root.json");
  const json = (b) => JSON.parse(b.toString("utf8"));
  const ts = await get(`${base}metadata/timestamp.json`);
  save(dest, "metadata/timestamp.json", ts);
  const snapName = Object.keys(json(ts).signed.meta)[0];
  const snap = await get(`${base}metadata/${snapName}`);
  save(dest, `metadata/${snapName}`, snap);
  const targets = new Set();
  for (const role of Object.keys(json(snap).signed.meta)) {
    const b = await get(`${base}metadata/${role}`);
    save(dest, `metadata/${role}`, b);
    for (const t of Object.keys(json(b).signed.targets ?? {})) targets.add(t);
  }
  for (const t of [...targets].sort()) save(dest, `targets/${t}`, await get(`${base}targets/${t}`));
  process.stdout.write(`mirrored ${n} root version(s) and ${targets.size} target(s) from ${base}\n`);
  return 0;
}

main(process.argv.slice(2)).then((c) => { process.exitCode = c; }, (e) => { process.stderr.write(`mirror: ${e.message}\n`); process.exitCode = 1; });
