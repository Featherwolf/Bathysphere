#!/usr/bin/env node
// SPDX-License-Identifier: GPL-2.0-or-later
//
// catalog-info.mjs <published dir> <id> <version>
//
// What the published catalog (the `published` branch: targets/index/catalog.json) already holds
// for a plugin id, compared with a new version by semver precedence (SPEC §9.1, pre-releases
// included). Prints {"published": [...], "previous": <highest published> | null,
// "newer": <version is above every published one>, "previousTarget": <path of its .bpk> | null}.
// An absent catalog (no package published yet) counts as empty.

import fs from "node:fs";
import path from "node:path";

const SEMVER = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*))*))?(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$/;

export function parse(v) {
  const m = SEMVER.exec(v);
  if (!m) throw new Error(`not a semver version: ${JSON.stringify(v).slice(0, 80)}`);
  return { nums: [BigInt(m[1]), BigInt(m[2]), BigInt(m[3])], pre: m[4] ? m[4].split(".") : [] };
}

/** Semver 2.0 precedence: <0, 0, >0. Build metadata is ignored. */
export function compare(a, b) {
  const x = parse(a), y = parse(b);
  for (let i = 0; i < 3; i++) if (x.nums[i] !== y.nums[i]) return x.nums[i] < y.nums[i] ? -1 : 1;
  if (!x.pre.length || !y.pre.length) return x.pre.length === y.pre.length ? 0 : x.pre.length ? -1 : 1;
  for (let i = 0; i < Math.max(x.pre.length, y.pre.length); i++) {
    const p = x.pre[i], q = y.pre[i];
    if (p === undefined) return -1;
    if (q === undefined) return 1;
    const pn = /^\d+$/.test(p), qn = /^\d+$/.test(q);
    if (pn && qn) { const d = BigInt(p) - BigInt(q); if (d !== 0n) return d < 0n ? -1 : 1; continue; }
    if (pn !== qn) return pn ? -1 : 1;
    if (p !== q) return p < q ? -1 : 1;
  }
  return 0;
}

function main([dir, id, version]) {
  if (!dir || !id || !version) { process.stderr.write("usage: catalog-info.mjs <published dir> <id> <version>\n"); return 2; }
  parse(version);
  let catalog = { plugins: [] };
  const f = path.join(dir, "targets/index/catalog.json");
  if (fs.existsSync(f)) catalog = JSON.parse(fs.readFileSync(f, "utf8"));
  const entry = (catalog.plugins ?? []).find((p) => p.id === id);
  const published = (entry?.versions ?? []).map((v) => v.version).sort(compare);
  const previous = published.length ? published[published.length - 1] : null;
  const newer = published.every((v) => compare(version, v) > 0);
  const previousTarget = previous ? `targets/packages/${id}/${id}-${previous}.bpk` : null;
  process.stdout.write(JSON.stringify({ published, previous, newer, previousTarget }) + "\n");
  return 0;
}

process.exitCode = main(process.argv.slice(2));
