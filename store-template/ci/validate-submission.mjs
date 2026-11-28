#!/usr/bin/env node
// SPDX-License-Identifier: GPL-2.0-or-later
//
// validate-submission.mjs <submissions/<id>.json> [--name <path in the repository>]
//
// Checks a submission (SPEC §9.3) against the rules of schemas/submission.schema.json and the
// ones a schema cannot say: the file is named submissions/<id>.json, it is one JSON object of at
// most 16 KiB of UTF-8 with no duplicate keys and no lone surrogate escapes (SPEC Conventions).
// No dependencies, so it runs before anything is installed. On success it prints one line of
// JSON for the next steps:
//   {"id", "repo", "commit", "cmd", "cmdIsDefault", "sha256"}
// sha256 is the digest of the file's bytes; the trusted review is filed under it, and the
// release job only publishes a build whose review was made for exactly these bytes.
// Exit codes: 0 valid, 1 invalid (the reasons on stderr), 2 usage.

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

// The packer from the plugin's own locked devDependency @bathysphere/plugin-cli: it builds and
// writes <id>-<version>.bpk deterministically. --no: never install anything (there is no network).
export const DEFAULT_CMD = "npx --no bathys-plugin pack";
const MAX_BYTES = 16 * 1024;
const ID_RE = /^[a-z0-9]+(\.[a-z0-9-]+){2,}$/;
const COMMIT_RE = /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/;
const LABEL_RE = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/;
const SEG_RE = /^[A-Za-z0-9_][A-Za-z0-9._-]{0,99}$/;
const LOCAL_SUFFIXES = ["localhost", "local", "internal", "lan", "localdomain", "home.arpa"];

/** Strict JSON parse: duplicate keys, lone surrogates and trailing data are errors. */
export function strictParse(text) {
  let i = 0;
  const fail = (m) => { throw new Error(`invalid JSON at offset ${i}: ${m}`); };
  const ws = () => { while (i < text.length && " \t\n\r".includes(text[i])) i++; };
  const str = () => {
    i++; // opening quote
    let out = "";
    for (;;) {
      if (i >= text.length) fail("unterminated string");
      const c = text[i++];
      if (c === '"') break;
      if (c < " ") fail("control character in a string");
      if (c !== "\\") { out += c; continue; }
      const e = text[i++];
      const simple = { '"': '"', "\\": "\\", "/": "/", b: "\b", f: "\f", n: "\n", r: "\r", t: "\t" };
      if (e in simple) { out += simple[e]; continue; }
      if (e !== "u") fail("bad escape");
      const hex = text.slice(i, i + 4);
      if (!/^[0-9a-fA-F]{4}$/.test(hex)) fail("bad \\u escape");
      i += 4;
      out += String.fromCharCode(parseInt(hex, 16));
    }
    // A lone surrogate (escaped or not) invalidates the whole document (SPEC Conventions).
    if (!out.isWellFormed()) fail("lone UTF-16 surrogate");
    return out;
  };
  const val = () => {
    ws();
    const c = text[i];
    if (c === "{") {
      i++;
      const obj = Object.create(null);
      ws();
      if (text[i] === "}") { i++; return obj; }
      for (;;) {
        ws();
        if (text[i] !== '"') fail("expected a key");
        const k = str();
        if (Object.prototype.hasOwnProperty.call(obj, k)) fail(`duplicate key ${JSON.stringify(k)}`);
        ws();
        if (text[i++] !== ":") fail("expected ':'");
        obj[k] = val();
        ws();
        if (text[i] === ",") { i++; continue; }
        if (text[i] === "}") { i++; return obj; }
        fail("expected ',' or '}'");
      }
    }
    if (c === "[") {
      i++;
      const arr = [];
      ws();
      if (text[i] === "]") { i++; return arr; }
      for (;;) {
        arr.push(val());
        ws();
        if (text[i] === ",") { i++; continue; }
        if (text[i] === "]") { i++; return arr; }
        fail("expected ',' or ']'");
      }
    }
    if (c === '"') return str();
    const m = /^(?:-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?|true|false|null)/.exec(text.slice(i));
    if (!m) fail("unexpected token");
    i += m[0].length;
    return JSON.parse(m[0]);
  };
  const v = val();
  ws();
  if (i !== text.length) fail("data after the JSON value");
  return v;
}

const isObj = (v) => v !== null && typeof v === "object" && !Array.isArray(v);

export function checkHost(host) {
  if (host.length > 253) return "host longer than 253 characters";
  const labels = host.split(".");
  if (labels.length < 2) return "host needs at least two labels";
  if (!labels.every((l) => LABEL_RE.test(l))) return "host labels are lowercase letters, digits and inner hyphens";
  if (!/^[a-z]/.test(labels.at(-1))) return "the last host label starts with a letter (no IP literals)";
  for (const s of LOCAL_SUFFIXES) if (host === s || host.endsWith(`.${s}`)) return `${s} names are not public`;
  return null;
}

export function checkRepo(repo) {
  if (repo.length > 512) return "longer than 512 characters";
  if (!repo.startsWith("https://")) return "must be an https:// URL";
  const rest = repo.slice("https://".length);
  const slash = rest.indexOf("/");
  if (slash < 0) return "needs a path (owner/name)";
  const host = rest.slice(0, slash);
  const h = checkHost(host);
  if (h) return h;
  const segs = rest.slice(slash + 1).split("/");
  if (segs.length < 2 || segs.length > 8) return "the path has 2 to 8 segments";
  if (!segs.every((s) => SEG_RE.test(s))) return "path segments are [A-Za-z0-9._-] and start with a letter, digit or _ (no credentials, port, query or fragment)";
  return null;
}

/** Validate the bytes of a submission named `name` (its path in the repository). */
export function validateSubmission(bytes, name) {
  const errors = [];
  const err = (m) => errors.push(m);
  if (bytes.length > MAX_BYTES) return { errors: [`larger than ${MAX_BYTES} bytes`] };
  if (bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) return { errors: ["starts with a byte order mark"] };
  let text;
  try { text = new TextDecoder("utf-8", { fatal: true }).decode(bytes); } catch { return { errors: ["not UTF-8"] }; }
  let doc;
  try { doc = strictParse(text); } catch (e) { return { errors: [e.message] }; }
  if (!isObj(doc)) return { errors: ["must be a JSON object"] };

  for (const k of Object.keys(doc)) if (!["$schema", "id", "source", "build"].includes(k)) err(`unknown field ${JSON.stringify(k)}`);
  if ("$schema" in doc && typeof doc.$schema !== "string") err("$schema must be a string");
  if (typeof doc.id !== "string") err("id is required (a string)");
  else if (doc.id.length > 128 || !ID_RE.test(doc.id)) err("id must be reverse-DNS: ^[a-z0-9]+(\\.[a-z0-9-]+){2,}$, at most 128 characters");

  if (!isObj(doc.source)) err("source is required (an object)");
  else {
    for (const k of Object.keys(doc.source)) if (!["repo", "commit"].includes(k)) err(`unknown field source.${k}`);
    if (typeof doc.source.repo !== "string") err("source.repo is required (a string)");
    else { const r = checkRepo(doc.source.repo); if (r) err(`source.repo: ${r}`); }
    if (typeof doc.source.commit !== "string") err("source.commit is required (a string)");
    else if (!COMMIT_RE.test(doc.source.commit)) err("source.commit must be a full lowercase commit id (40 or 64 hex), not a branch or tag");
  }

  if (!isObj(doc.build)) err("build is required (an object, {} for the default command)");
  else {
    for (const k of Object.keys(doc.build)) if (k !== "cmd") err(`unknown field build.${k}`);
    if ("cmd" in doc.build) {
      const c = doc.build.cmd;
      if (typeof c !== "string" || c.length < 1 || c.length > 1024 || !/^[\x20-\x7e]+$/.test(c)) err("build.cmd must be 1 to 1024 characters of printable ASCII");
    }
  }

  if (name !== undefined && typeof doc.id === "string") {
    const expect = `submissions/${doc.id}.json`;
    if (name !== expect) err(`the file must be named ${expect}`);
  }
  if (errors.length) return { errors };
  const cmd = doc.build.cmd ?? DEFAULT_CMD;
  return {
    errors: [],
    value: {
      id: doc.id,
      repo: doc.source.repo,
      commit: doc.source.commit,
      cmd,
      cmdIsDefault: doc.build.cmd === undefined,
      sha256: crypto.createHash("sha256").update(bytes).digest("hex"),
    },
  };
}

function main(argv) {
  let file, name;
  for (let k = 0; k < argv.length; k++) {
    if (argv[k] === "--name") name = argv[++k];
    else if (!file) file = argv[k];
    else { process.stderr.write("usage: validate-submission.mjs <file> [--name submissions/<id>.json]\n"); return 2; }
  }
  if (!file || (argv.includes("--name") && name === undefined)) { process.stderr.write("usage: validate-submission.mjs <file> [--name submissions/<id>.json]\n"); return 2; }
  const bytes = fs.readFileSync(file);
  const r = validateSubmission(bytes, name ?? path.posix.join("submissions", path.basename(file)));
  if (r.errors.length) {
    // Messages are ours; submission text is only ever quoted through JSON.stringify.
    for (const e of r.errors) process.stderr.write(`invalid submission: ${e}\n`);
    return 1;
  }
  process.stdout.write(JSON.stringify(r.value) + "\n");
  return 0;
}

const isMain = (() => {
  try { return import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href; } catch { return false; }
})();
if (isMain) process.exitCode = main(process.argv.slice(2));
