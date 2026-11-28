#!/usr/bin/env node
// SPDX-License-Identifier: GPL-2.0-or-later
//
// check-published.mjs <catalog dir> <sha256 of the first root>
//
// Before a job signs anything, prove that the `published` branch it starts from is what the
// catalog's keys signed, and that the unsigned configuration beside it cannot steer the signing.
// Anyone who can push to the branch could otherwise, for example, put their own key into
// bathys-catalog.json's `plugins` delegation and their own plugins.json beside it. The next
// release would then sign a targets.json that delegates to them, and its own verification would
// pass because the result is consistent. Checked here, signatures only (no expiry, so a frozen
// catalog can still be repaired):
//
//   1. metadata/1.root.json has the sha256 pinned on the default branch (ci/pins.env
//      CATALOG_ROOT_SHA256, set at the key ceremony; hostd ships the same file);
//   2. every later N.root.json is signed by a threshold of the previous root's root keys and of
//      its own (TUF 5.3.4), and metadata/root.json is the newest of them;
//   3. targets.json is signed by a threshold of the newest root's targets keys;
//   4. plugins.json is signed by a threshold of the keys targets.json delegates `plugins` to;
//   5. bathys-catalog.json names exactly those delegation keys and that threshold.
//
// Signed bytes are the OLPC canonical JSON of `signed` (what tough verifies): keys sorted, no
// whitespace, only `"` and `\` escaped in strings. Exit 0 ok, 1 refused.

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const SPKI_PREFIX = Buffer.from("302a300506032b6570032100", "hex");

export function canonical(v) {
  if (v === null) return "null";
  if (typeof v === "boolean") return v ? "true" : "false";
  if (typeof v === "number") {
    if (!Number.isSafeInteger(v)) throw new Error("canonical JSON has integers only");
    return String(v);
  }
  if (typeof v === "string") return `"${v.replace(/[\\"]/g, (c) => `\\${c}`)}"`;
  if (Array.isArray(v)) return `[${v.map(canonical).join(",")}]`;
  const keys = Object.keys(v).sort((a, b) => (Buffer.compare(Buffer.from(a), Buffer.from(b))));
  return `{${keys.map((k) => `${canonical(k)}:${canonical(v[k])}`).join(",")}}`;
}

function publicKey(key) {
  if (key?.keytype !== "ed25519" || key?.scheme !== "ed25519" || !/^[0-9a-f]{64}$/.test(key?.keyval?.public ?? "")) {
    throw new Error("only ed25519 keys are expected");
  }
  return crypto.createPublicKey({ key: Buffer.concat([SPKI_PREFIX, Buffer.from(key.keyval.public, "hex")]), format: "der", type: "spki" });
}

/** Number of distinct keys among `keyids` whose signature over `doc.signed` verifies. */
function countValid(doc, keyids, keys) {
  const msg = Buffer.from(canonical(doc.signed), "utf8");
  const ok = new Set();
  for (const s of doc.signatures ?? []) {
    if (!keyids.includes(s.keyid) || ok.has(s.keyid) || !keys[s.keyid]) continue;
    if (!/^[0-9a-f]{128}$/.test(s.sig ?? "")) continue;
    if (crypto.verify(null, msg, publicKey(keys[s.keyid]), Buffer.from(s.sig, "hex"))) ok.add(s.keyid);
  }
  return ok.size;
}

function role(root, name) {
  const r = root.signed.roles?.[name];
  if (!r || !Array.isArray(r.keyids) || !Number.isInteger(r.threshold) || r.threshold < 1) throw new Error(`root has no valid ${name} role`);
  return r;
}

export function check(dir, pinned) {
  const read = (f) => fs.readFileSync(path.join(dir, f));
  const json = (f) => JSON.parse(read(f).toString("utf8"));
  const first = read("metadata/1.root.json");
  const sha = crypto.createHash("sha256").update(first).digest("hex");
  if (sha !== pinned) throw new Error(`metadata/1.root.json is not the pinned root (sha256 ${sha}, pinned ${pinned})`);
  let root = JSON.parse(first.toString("utf8"));
  const self = role(root, "root");
  if (countValid(root, self.keyids, root.signed.keys) < self.threshold) throw new Error("1.root.json is not signed by its own root keys");
  for (let n = 2; fs.existsSync(path.join(dir, `metadata/${n}.root.json`)); n++) {
    const next = json(`metadata/${n}.root.json`);
    if (next.signed?.version !== n) throw new Error(`${n}.root.json has version ${next.signed?.version}`);
    const prev = role(root, "root");
    const own = role(next, "root");
    if (countValid(next, prev.keyids, root.signed.keys) < prev.threshold) throw new Error(`${n}.root.json lacks a threshold of root ${n - 1}'s root keys`);
    if (countValid(next, own.keyids, next.signed.keys) < own.threshold) throw new Error(`${n}.root.json lacks a threshold of its own root keys`);
    root = next;
  }
  if (canonical(json("metadata/root.json")) !== canonical(root)) throw new Error("metadata/root.json is not the newest N.root.json");

  const targets = json("metadata/targets.json");
  const tr = role(root, "targets");
  if (countValid(targets, tr.keyids, root.signed.keys) < tr.threshold) throw new Error("targets.json is not signed by the root's targets keys");
  const del = (targets.signed.delegations?.roles ?? []).find((r) => r.name === "plugins");
  if (!del) throw new Error("targets.json delegates no `plugins` role");
  const dkeys = targets.signed.delegations.keys ?? {};
  const plugins = json("metadata/plugins.json");
  if (countValid(plugins, del.keyids, dkeys) < del.threshold) throw new Error("plugins.json is not signed by the keys targets.json delegates to");

  const config = json("bathys-catalog.json");
  const signedSet = del.keyids.map((id) => dkeys[id]?.keyval?.public).sort().join(",");
  const configSet = (config.plugins?.keys ?? []).map((k) => k?.keyval?.public).sort().join(",");
  if (signedSet !== configSet || config.plugins?.threshold !== del.threshold) {
    throw new Error("bathys-catalog.json names other `plugins` delegation keys than the signed targets.json (only release.yml mode rotate-plugins changes them)");
  }
  return { root: root.signed.version, targets: targets.signed.version, plugins: plugins.signed.version };
}

function main([dir, pinned]) {
  if (!dir || !/^[0-9a-f]{64}$/.test(pinned ?? "") || /^0{64}$/.test(pinned)) {
    process.stderr.write("usage: check-published.mjs <catalog dir> <sha256 of metadata/1.root.json> (CATALOG_ROOT_SHA256 in ci/pins.env, set at the key ceremony)\n");
    return 2;
  }
  try {
    const v = check(dir, pinned);
    process.stderr.write(`published branch signed: root v${v.root}, targets v${v.targets}, plugins v${v.plugins}\n`);
    return 0;
  } catch (e) {
    process.stderr.write(`the published branch is not what the catalog's keys signed: ${e.message}; nothing was signed\n`);
    return 1;
  }
}

const isMain = (() => {
  try { return import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href; } catch { return false; }
})();
if (isMain) process.exitCode = main(process.argv.slice(2));
