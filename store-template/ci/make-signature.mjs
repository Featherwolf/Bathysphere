#!/usr/bin/env node
// SPDX-License-Identifier: GPL-2.0-or-later
//
// make-signature.mjs extract <request.json> <canonical.bin>
// make-signature.mjs wrap <request.json> <signature.bin> <public key .pem> <out sig.json>
//
// For root keys that live on a hardware token (KEY-CEREMONY.md). `bathys-catalog sign --request`
// needs the private key as a file; a token never gives it out, so the key holder instead
//   1. extracts the exact bytes to sign from the signing request (`extract`): the request's
//      sha256 is checked, and the holder compares it with the value read out at the ceremony;
//   2. signs those bytes on the token with plain Ed25519 (PureEdDSA over the whole message, no
//      pre-hash), e.g. `pkcs11-tool --sign --mechanism EDDSA`, giving 64 raw signature bytes;
//   3. wraps the raw signature into the detached-signature file `bathys-catalog sign <repo>
//      --root-signature` attaches (`wrap`). The signature is verified against the public key and
//      the key must be one the request is for (its TUF key id is computed from the public key).
// Node only, no dependencies, so it runs on the offline machine.

import crypto from "node:crypto";
import fs from "node:fs";

const SPKI_PREFIX = Buffer.from("302a300506032b6570032100", "hex"); // Ed25519 SubjectPublicKeyInfo

function loadRequest(file) {
  const r = JSON.parse(fs.readFileSync(file, "utf8"));
  if (r.schema !== "bathysphere.signing-request/1") throw new Error(`${file} is not a bathysphere signing request`);
  const bytes = Buffer.from(r.canonical, "hex");
  const sha = crypto.createHash("sha256").update(bytes).digest("hex");
  if (sha !== r.sha256) throw new Error("the signing request is damaged: its sha256 does not match its bytes");
  return { r, bytes };
}

/** TUF key id of an Ed25519 key: sha256 of the canonical JSON of its key object. */
export function keyId(publicHex) {
  return crypto.createHash("sha256")
    .update(`{"keytype":"ed25519","keyval":{"public":"${publicHex}"},"scheme":"ed25519"}`)
    .digest("hex");
}

function main(argv) {
  const [cmd, ...a] = argv;
  if (cmd === "extract" && a.length === 2) {
    const { r, bytes } = loadRequest(a[0]);
    fs.writeFileSync(a[1], bytes);
    process.stdout.write(`${r.role} version ${r.version}: ${bytes.length} bytes, sha256 ${r.sha256}\n` +
      "compare this sha256 with the value read out at the ceremony before signing\n");
    return 0;
  }
  if (cmd === "wrap" && a.length === 4) {
    const { r, bytes } = loadRequest(a[0]);
    const sig = fs.readFileSync(a[1]);
    if (sig.length !== 64) throw new Error(`an Ed25519 signature is 64 bytes, ${a[1]} has ${sig.length}`);
    const pub = crypto.createPublicKey(fs.readFileSync(a[2]));
    const der = pub.export({ type: "spki", format: "der" });
    if (der.length !== 44 || !der.subarray(0, 12).equals(SPKI_PREFIX)) throw new Error(`${a[2]} is not an Ed25519 public key`);
    if (!crypto.verify(null, bytes, pub, sig)) throw new Error("the signature does not verify with this public key over the request's bytes");
    const id = keyId(der.subarray(12).toString("hex"));
    if (!r.keyids.includes(id) && !(r.previousKeyids ?? []).includes(id)) throw new Error(`key ${id} is not one of the keys this request is for`);
    const out = { schema: "bathysphere.signature/1", role: r.role, version: r.version, sha256: r.sha256, keyid: id, sig: sig.toString("hex") };
    fs.writeFileSync(a[3], JSON.stringify(out, null, 2) + "\n", { flag: "wx" });
    process.stdout.write(`signed ${r.role} version ${r.version} (sha256 ${r.sha256}) with key ${id}\n`);
    return 0;
  }
  process.stderr.write("usage: make-signature.mjs extract <request.json> <canonical.bin>\n" +
    "       make-signature.mjs wrap <request.json> <signature.bin> <public key .pem> <out sig.json>\n");
  return 2;
}

try { process.exitCode = main(process.argv.slice(2)); } catch (e) { process.stderr.write(`make-signature: ${e.message}\n`); process.exitCode = 1; }
