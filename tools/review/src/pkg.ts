// SPDX-License-Identifier: GPL-2.0-or-later
// Load a plugin package for review, from an unpacked directory or a .bpk (SPEC §3.1).
// Nothing from the package is executed or written to disk. Extraction rules that the store
// enforces (bathys-store) are reported as findings so the approver sees why a package is refused.

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { readBpk } from "./tar.js";
import { PACKAGE_LIMITS } from "./spec.js";
import type { LoadedPackage, PackageEntry, RawFinding } from "./types.js";

const SKIP_DIRS = new Set(["node_modules", ".git"]);

function problem(severity: RawFinding["severity"], rule: string, file: string, message: string, evidence = ""): RawFinding {
  return { rule, severity, category: "package", file, line: 0, message, evidence };
}

/** Normalize an archive member name. Returns the clean path or a reason it is not allowed. */
export function normalizeEntryName(raw: string): { path: string } | { error: string; path: string } {
  // The archive root itself (`tar -C dir .` writes "./") is not an entry.
  if (raw === "." || raw === "./") return { path: "" };
  let p = raw.replace(/^\.\/+/, "");
  const isDir = p.endsWith("/");
  if (isDir) p = p.replace(/\/+$/, "");
  if (raw.startsWith("/") || /^[A-Za-z]:[\\/]/.test(raw)) return { error: "absolute path", path: p };
  if (raw.includes("\\")) return { error: "backslash in path", path: p };
  const segs = p.split("/");
  if (segs.some((s) => s === "..")) return { error: "'..' path segment", path: p };
  if (segs.some((s) => s === "" || s === ".")) return { error: "empty or '.' path segment", path: p };
  if (!PACKAGE_LIMITS.nameRe.test(p)) return { error: "characters outside [A-Za-z0-9._/-]", path: p };
  // bathys-store MAX_PATH_BYTES (crates/bathys-store/src/package/mod.rs).
  if (Buffer.byteLength(p) > PACKAGE_LIMITS.maxPathBytes) return { error: `longer than ${PACKAGE_LIMITS.maxPathBytes} bytes`, path: p };
  return { path: p };
}

export async function loadPackage(input: string): Promise<LoadedPackage> {
  const abs = path.resolve(input);
  const st = fs.statSync(abs);
  if (st.isDirectory()) return loadDir(abs);
  return loadBpkFile(abs);
}

async function loadBpkFile(abs: string): Promise<LoadedPackage> {
  const gz = fs.readFileSync(abs);
  const sha256 = crypto.createHash("sha256").update(gz).digest("hex");
  const tooBig = gz.length > PACKAGE_LIMITS.maxCompressedBytes;
  const pkg: LoadedPackage = {
    source: { path: abs, kind: "bpk", sha256, compressedBytes: gz.length },
    files: new Map(),
    entries: [],
    problems: [],
    skipped: [],
  };
  if (tooBig) pkg.problems.push(problem("high", "package.too-large", "", `the .bpk is ${(gz.length / 1048576).toFixed(1)} MiB; the store refuses archives over ${PACKAGE_LIMITS.maxCompressedBytes / 1048576} MiB before reading them`));
  const r = await readBpk(gz, PACKAGE_LIMITS.maxUncompressedBytes);
  for (const e of r.errors) pkg.problems.push(problem("high", "package.corrupt", "", `the .bpk cannot be read completely: ${e}`));
  for (const a of r.ambiguities) pkg.problems.push(problem("high", "package.ambiguous-archive", "", `archive is read differently by different tar/gzip implementations (${a}); what is reviewed may not be what gets installed. Rebuild it with bathys-plugin pack`));
  if (r.tooLarge) {
    pkg.problems.push(problem("high", "package.too-large", "", `uncompressed size exceeds ${PACKAGE_LIMITS.maxUncompressedBytes / 1048576} MiB; the store refuses it (only the first part was reviewed)`));
  }
  const seen = new Map<string, number>();
  for (const e of r.entries) {
    const norm = normalizeEntryName(e.name);
    const p = norm.path;
    if (p === "" && !("error" in norm) && e.type === "dir") continue;
    if (e.type === "file" && e.name.endsWith("/")) {
      // Old readers treat a regular-file entry whose name ends in "/" as a directory.
      pkg.problems.push(problem("high", "package.ambiguous-archive", p, "regular-file entry whose name ends with '/'; readers disagree whether it is a file or a directory", JSON.stringify(e.name).slice(0, 200)));
    }
    if ("error" in norm) {
      pkg.problems.push(problem("high", "package.bad-path", p, `entry name not allowed (${norm.error}); the store refuses the package`, JSON.stringify(e.name).slice(0, 200)));
    }
    const type: PackageEntry["type"] = e.type === "file" ? "file" : e.type === "dir" ? "dir" : e.type === "symlink" ? "symlink" : e.type === "hardlink" ? "hardlink" : "other";
    pkg.entries.push({ path: p, type, size: e.size, ...(e.linkName ? { linkTarget: e.linkName } : {}) });
    if (type === "symlink" || type === "hardlink" || type === "other") {
      pkg.problems.push(problem("high", "package.special-entry", p, `${type === "other" ? `special file (tar type '${e.typeflag}')` : type} in package; only regular files and directories are allowed, the store refuses it`, e.linkName ? `-> ${e.linkName}` : ""));
      continue;
    }
    if (type !== "file" || "error" in norm) continue;
    const prev = seen.get(p) ?? 0;
    seen.set(p, prev + 1);
    if (prev > 0) {
      pkg.problems.push(problem("high", "package.duplicate-entry", p, "the archive contains this path more than once; what a reviewer reads and what gets extracted can differ", `${prev + 1} copies`));
    }
    pkg.files.set(p, e.data);
  }
  if (r.entries.length > PACKAGE_LIMITS.maxEntries) {
    pkg.problems.push(problem("high", "package.too-many-entries", "", `${r.entries.length} entries (limit ${PACKAGE_LIMITS.maxEntries}); the store refuses it`));
  }
  return pkg;
}

function loadDir(root: string): LoadedPackage {
  const pkg: LoadedPackage = { source: { path: root, kind: "dir" }, files: new Map(), entries: [], problems: [], skipped: [] };
  let total = 0;
  const walk = (dir: string) => {
    for (const d of fs.readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      const abs = path.join(dir, d.name);
      const rel = path.relative(root, abs).split(path.sep).join("/");
      if (d.isDirectory() && SKIP_DIRS.has(d.name)) {
        pkg.skipped.push(rel + "/");
        continue;
      }
      const lst = fs.lstatSync(abs);
      const norm = normalizeEntryName(rel);
      if ("error" in norm) pkg.problems.push(problem("high", "package.bad-path", rel, `file name not allowed in a package (${norm.error})`, JSON.stringify(rel)));
      if (lst.isSymbolicLink()) {
        const target = fs.readlinkSync(abs);
        pkg.entries.push({ path: rel, type: "symlink", size: 0, linkTarget: target });
        pkg.problems.push(problem("high", "package.special-entry", rel, "symlink in package; only regular files and directories are allowed, the store refuses it", `-> ${target}`));
        continue;
      }
      if (lst.isDirectory()) {
        pkg.entries.push({ path: rel, type: "dir", size: 0 });
        walk(abs);
        continue;
      }
      if (!lst.isFile()) {
        pkg.entries.push({ path: rel, type: "other", size: 0 });
        pkg.problems.push(problem("high", "package.special-entry", rel, "special file in package; the store refuses it"));
        continue;
      }
      if (lst.nlink > 1) {
        pkg.problems.push(problem("low", "package.hardlink", rel, "file has more than one hard link on disk; a .bpk built from this tree must store it as a regular file"));
      }
      total += lst.size;
      pkg.entries.push({ path: rel, type: "file", size: lst.size });
      if (total > PACKAGE_LIMITS.maxUncompressedBytes) {
        pkg.problems.push(problem("high", "package.too-large", "", `more than ${PACKAGE_LIMITS.maxUncompressedBytes / 1048576} MiB of files; the store refuses it (the rest was not read)`));
        throw new StopWalk();
      }
      pkg.files.set(rel, fs.readFileSync(abs));
    }
  };
  try {
    walk(root);
  } catch (e) {
    if (!(e instanceof StopWalk)) throw e;
  }
  if (pkg.entries.length > PACKAGE_LIMITS.maxEntries) {
    pkg.problems.push(problem("high", "package.too-many-entries", "", `${pkg.entries.length} entries (limit ${PACKAGE_LIMITS.maxEntries}); the store refuses it`));
  }
  return pkg;
}

class StopWalk extends Error {}

/**
 * Digest of a package's contents: sha256 over the sorted (path, sha256(content)) pairs. Identifies what
 * was reviewed independently of how it was packed, so later stages can check they see the same package.
 */
export function contentDigest(files: ReadonlyMap<string, Buffer>): string {
  const h = crypto.createHash("sha256");
  for (const p of [...files.keys()].sort()) h.update(`${p}\0${crypto.createHash("sha256").update(files.get(p)!).digest("hex")}\n`);
  return h.digest("hex");
}

/** Is this file text we should scan line by line? (UTF-8 without NUL bytes in the first 8 KB.) */
export function isText(buf: Buffer): boolean {
  const head = buf.subarray(0, 8192);
  if (head.includes(0)) return false;
  // Reject invalid UTF-8 (replacement characters introduced by decoding).
  const s = head.toString("utf8");
  const bad = (s.match(/�/g) ?? []).length;
  return bad === 0 || bad / Math.max(1, s.length) < 0.001;
}

export type FileRole = "manifest" | "main" | "asset" | "i18n" | "doc" | "source" | "extra";

export function fileRole(p: string, kind: LoadedPackage["source"]["kind"], mainPath = "main.js"): FileRole {
  if (p === "manifest.json") return "manifest";
  if (p === mainPath) return "main";
  if (p.startsWith("assets/")) return "asset";
  if (/^i18n\/[^/]+\.json$/.test(p)) return "i18n";
  if (p === "README.md" || p === "LICENSE" || p === "CHANGELOG.md") return "doc";
  return kind === "dir" ? "source" : "extra";
}

/** Sniff a binary file's real type from magic bytes. */
export function sniff(buf: Buffer): string {
  const b = buf;
  if (b.length >= 8 && b.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))) return "png";
  if (b.length >= 3 && b[0] === 0xff && b[1] === 0xd8 && b[2] === 0xff) return "jpg";
  if (b.length >= 12 && b.subarray(0, 4).toString("ascii") === "RIFF" && b.subarray(8, 12).toString("ascii") === "WEBP") return "webp";
  if (b.length >= 4 && b[0] === 0x7f && b.subarray(1, 4).toString("ascii") === "ELF") return "elf";
  if (b.length >= 2 && b[0] === 0x4d && b[1] === 0x5a) return "pe";
  if (b.length >= 4 && b[0] === 0x00 && b.subarray(1, 4).toString("ascii") === "asm") return "wasm";
  if (b.length >= 4 && b.readUInt32BE(0) === 0xcafebabe) return "macho-fat";
  if (b.length >= 4 && [0xfeedface, 0xfeedfacf, 0xcefaedfe, 0xcffaedfe].includes(b.readUInt32BE(0))) return "macho";
  if (b.length >= 2 && b[0] === 0x1f && b[1] === 0x8b) return "gzip";
  if (b.length >= 4 && b.subarray(0, 4).toString("binary") === "PK\u0003\u0004") return "zip";
  if (b.length >= 2 && b.subarray(0, 2).toString("ascii") === "#!") return "script";
  if (isText(b)) return "text";
  return "binary";
}
