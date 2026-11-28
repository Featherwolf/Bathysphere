// SPDX-License-Identifier: MIT
/**
 * The `.bpk` archive (SPEC §3.1): a gzip-compressed POSIX ustar tar, written deterministically
 * in the layout bathys-store documents for its own writer, and read back strictly.
 *
 * Writer: every directory is listed explicitly; entries are sorted by path bytes with a
 * directory as `name/` (so it precedes its children); ustar headers (`ustar\0` `00`) with mode
 * 0644 for files and 0755 for directories, uid/gid 0, empty owner names, mtime 0; numbers as
 * zero-padded octal with a terminating NUL; a path over 100 bytes uses the ustar prefix when it
 * splits at a `/` (the shortest prefix that fits), otherwise a pax `path` record with the header
 * name holding the first 100 bytes; two zero blocks end the archive. The gzip member has a fixed
 * header and the encoder in `deflate.ts`. The same files always give the same bytes.
 */
import { gunzipStrict, gzip } from "./deflate.js";
import { MAX_ENTRIES, MAX_PATH_BYTES, MAX_UNCOMPRESSED_BYTES } from "./project.js";

const BLOCK = 512;
const NAME_CHARS = /^[A-Za-z0-9._/-]+$/;

export class ArchiveError extends Error {}

/** A normalized package path: `[A-Za-z0-9._/-]`, no leading `/` or `./`, no empty, `.` or `..` segments. */
export function isArchivePath(p: string): boolean {
  if (!p || p.length > MAX_PATH_BYTES || !NAME_CHARS.test(p) || p.startsWith("/")) return false;
  return p.split("/").every((s) => s !== "" && s !== "." && s !== "..");
}

function octal(h: Uint8Array, off: number, width: number, value: number): void {
  const digits = width - 1;
  const s = value.toString(8).padStart(digits, "0");
  if (s.length > digits) throw new ArchiveError(`value ${value} does not fit a ${width}-byte octal field`);
  for (let i = 0; i < digits; i++) h[off + i] = s.charCodeAt(i);
  h[off + digits] = 0;
}

function ascii(h: Uint8Array, off: number, max: number, s: string): void {
  if (s.length > max) throw new ArchiveError(`"${s}" is longer than ${max} bytes`);
  for (let i = 0; i < s.length; i++) h[off + i] = s.charCodeAt(i);
}

function header(name: string, prefix: string, typeflag: string, size: number, mode: number): Uint8Array {
  const h = new Uint8Array(BLOCK);
  ascii(h, 0, 100, name);
  octal(h, 100, 8, mode);
  octal(h, 108, 8, 0);
  octal(h, 116, 8, 0);
  octal(h, 124, 12, size);
  octal(h, 136, 12, 0);
  h[156] = typeflag.charCodeAt(0);
  ascii(h, 257, 6, "ustar\0");
  ascii(h, 263, 2, "00");
  octal(h, 329, 8, 0);
  octal(h, 337, 8, 0);
  ascii(h, 345, 155, prefix);
  h.fill(0x20, 148, 156);
  let sum = 0;
  for (let i = 0; i < BLOCK; i++) sum += h[i]!;
  const s = sum.toString(8).padStart(6, "0");
  for (let i = 0; i < 6; i++) h[148 + i] = s.charCodeAt(i);
  h[154] = 0;
  h[155] = 0x20;
  return h;
}

/** `"<len> <key>=<value>\n"` where `<len>` counts the whole record including itself. */
export function paxRecord(key: string, value: string): string {
  const body = key.length + value.length + 3;
  let len = body + String(body).length;
  if (String(len).length !== String(body).length) len = body + String(len).length;
  return `${len} ${key}=${value}\n`;
}

/** The shortest ustar prefix split of `path` (≤ 155 + `/` + ≤ 100 bytes, non-empty name). */
function ustarSplit(path: string): [string, string] | undefined {
  if (path.length <= 100) return ["", path];
  for (let i = 1; i <= 155 && i < path.length; i++) {
    if (path[i] !== "/") continue;
    const rest = path.length - i - 1;
    if (rest > 0 && rest <= 100) return [path.slice(0, i), path.slice(i + 1)];
  }
  return undefined;
}

function padded(n: number): number {
  return Math.ceil(n / BLOCK) * BLOCK;
}

/** The uncompressed tar of `files` (package path → content). */
export function packTar(files: ReadonlyMap<string, Uint8Array>): Uint8Array {
  const dirs = new Set<string>();
  for (const p of files.keys()) {
    if (!isArchivePath(p)) throw new ArchiveError(`${JSON.stringify(p)} is not a valid package path`);
    const segs = p.split("/");
    for (let i = 1; i < segs.length; i++) dirs.add(segs.slice(0, i).join("/"));
  }
  for (const d of dirs) if (files.has(d)) throw new ArchiveError(`${d} is both a file and a directory`);
  if (files.size + dirs.size > MAX_ENTRIES) throw new ArchiveError(`${files.size + dirs.size} entries; at most ${MAX_ENTRIES} (SPEC §3.1)`);
  const order: { key: string; data?: Uint8Array }[] = [...[...dirs].map((d) => ({ key: `${d}/` })), ...[...files].map(([k, data]) => ({ key: k, data }))];
  order.sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0)); // ASCII only, so code units = bytes
  const chunks: Uint8Array[] = [];
  let total = 0;
  const push = (c: Uint8Array) => {
    chunks.push(c);
    total += c.length;
  };
  const pushData = (d: Uint8Array) => {
    push(d);
    const pad = padded(d.length) - d.length;
    if (pad) push(new Uint8Array(pad));
  };
  for (const { key, data } of order) {
    const isDir = data === undefined;
    const typeflag = isDir ? "5" : "0";
    const mode = isDir ? 0o755 : 0o644;
    const size = isDir ? 0 : data.length;
    const split = ustarSplit(key);
    if (split) push(header(split[1], split[0], typeflag, size, mode));
    else {
      const rec = Buffer.from(paxRecord("path", key), "ascii");
      push(header("././@PaxHeader", "", "x", rec.length, 0o644));
      pushData(rec);
      push(header(key.slice(0, 100), "", typeflag, size, mode));
    }
    if (!isDir) pushData(data);
  }
  push(new Uint8Array(2 * BLOCK));
  const out = new Uint8Array(total);
  let off = 0;
  for (const c of chunks) {
    out.set(c, off);
    off += c.length;
  }
  return out;
}

/** A deterministic `.bpk` of `files`. */
export function packBpk(files: ReadonlyMap<string, Uint8Array>): Uint8Array {
  return gzip(packTar(files));
}

// ---------------------------------------------------------------------------------------------
// Strict reader
// ---------------------------------------------------------------------------------------------

export interface TarEntry {
  path: string;
  type: "file" | "dir";
  size: number;
  mode: number;
  uid: number;
  gid: number;
  mtime: number;
  /** Byte offset of the entry's (first) header in the tar. */
  offset: number;
}

export interface Archive {
  files: Map<string, Uint8Array>;
  dirs: Set<string>;
  entries: TarEntry[];
  tarBytes: number;
}

function readOctal(h: Uint8Array, off: number, width: number, what: string): number {
  let i = off;
  const end = off + width;
  let s = "";
  while (i < end && h[i] !== 0 && h[i] !== 0x20) s += String.fromCharCode(h[i++]!);
  // After the digits: only NULs or spaces, then nothing but NULs.
  for (; i < end; i++) if (h[i] !== 0 && h[i] !== 0x20) throw new ArchiveError(`${what}: bytes after the octal number`);
  if (!/^[0-7]*$/.test(s)) throw new ArchiveError(`${what}: not an octal number`);
  return s === "" ? 0 : parseInt(s, 8);
}

function readString(h: Uint8Array, off: number, width: number, what: string): string {
  let end = off;
  while (end < off + width && h[end] !== 0) end++;
  for (let i = end; i < off + width; i++) if (h[i] !== 0) throw new ArchiveError(`${what}: bytes after the terminating NUL`);
  return Buffer.from(h.subarray(off, end)).toString("latin1");
}

function parsePax(data: Uint8Array): Map<string, string> {
  const text = Buffer.from(data).toString("utf8");
  const out = new Map<string, string>();
  let i = 0;
  while (i < text.length) {
    const sp = text.indexOf(" ", i);
    if (sp < 0) throw new ArchiveError("malformed pax record");
    const len = Number(text.slice(i, sp));
    if (!Number.isInteger(len) || len <= 0 || i + len > text.length || text[i + len - 1] !== "\n") throw new ArchiveError("malformed pax record");
    const rec = text.slice(sp + 1, i + len - 1);
    const eq = rec.indexOf("=");
    if (eq < 0) throw new ArchiveError("malformed pax record");
    const key = rec.slice(0, eq);
    if (out.has(key)) throw new ArchiveError(`repeated pax key ${key}`);
    out.set(key, rec.slice(eq + 1));
    i += len;
  }
  return out;
}

/**
 * Reads a `.bpk` with the §3.1 rules and bathys-store's archive rules: one gzip member, ustar
 * headers with valid checksums and octal fields, regular files and directories only, normalized
 * names, no duplicates (also not ASCII-case-insensitively), no path that is both a file and a
 * directory, pax `x` headers only with a `path` the header name starts, two zero blocks at the
 * end and nothing but zeros after them, at most 2,000 entries and 50 MiB.
 */
export function readBpk(bpk: Uint8Array): Archive {
  const tar = gunzipStrict(bpk, MAX_UNCOMPRESSED_BYTES + 1024 * 1024);
  if (tar.length > MAX_UNCOMPRESSED_BYTES) throw new ArchiveError(`the tar is ${tar.length} bytes; at most 50 MiB (SPEC §3.1)`);
  return readTar(tar);
}

export function readTar(tar: Uint8Array): Archive {
  if (tar.length % BLOCK !== 0) throw new ArchiveError("the tar is not a whole number of 512-byte blocks");
  const files = new Map<string, Uint8Array>();
  const dirs = new Set<string>();
  const entries: TarEntry[] = [];
  const folded = new Map<string, string>();
  let off = 0;
  let pax: Map<string, string> | undefined;
  let paxOffset = 0;
  let ended = false;
  while (off + BLOCK <= tar.length) {
    const h = tar.subarray(off, off + BLOCK);
    if (h.every((b) => b === 0)) {
      if (off + 2 * BLOCK > tar.length || !tar.subarray(off + BLOCK, off + 2 * BLOCK).every((b) => b === 0)) throw new ArchiveError("the end-of-archive marker is not two zero blocks");
      if (!tar.subarray(off).every((b) => b === 0)) throw new ArchiveError("data after the end-of-archive marker");
      if (pax) throw new ArchiveError("a pax header without an entry");
      ended = true;
      break;
    }
    const magic = readString(h, 257, 6, "magic");
    if (magic !== "ustar" || h[263] !== 0x30 || h[264] !== 0x30) throw new ArchiveError(`entry at ${off}: not a POSIX ustar header`);
    const stored = readOctal(h, 148, 8, "checksum");
    let sum = 0;
    for (let i = 0; i < BLOCK; i++) sum += i >= 148 && i < 156 ? 0x20 : h[i]!;
    if (stored !== sum) throw new ArchiveError(`entry at ${off}: header checksum mismatch`);
    const name = readString(h, 0, 100, "name");
    const prefix = readString(h, 345, 155, "prefix");
    const typeflag = String.fromCharCode(h[156]!);
    const size = readOctal(h, 124, 12, "size");
    const mode = readOctal(h, 100, 8, "mode");
    const uid = readOctal(h, 108, 8, "uid");
    const gid = readOctal(h, 116, 8, "gid");
    const mtime = readOctal(h, 136, 12, "mtime");
    if (readString(h, 157, 100, "linkname") !== "" && (typeflag === "0" || typeflag === "5")) throw new ArchiveError(`entry at ${off}: a link name on a regular entry`);
    const dataStart = off + BLOCK;
    const dataEnd = dataStart + size;
    if (dataEnd > tar.length) throw new ArchiveError(`entry at ${off}: truncated data`);
    if (typeflag === "x") {
      if (pax) throw new ArchiveError(`entry at ${off}: two pax headers for one entry`);
      pax = parsePax(tar.subarray(dataStart, dataEnd));
      for (const k of pax.keys()) if (k !== "path" && !["mtime", "atime", "ctime", "uid", "gid", "uname", "gname", "comment"].includes(k)) throw new ArchiveError(`pax key ${k} is not allowed`);
      paxOffset = off;
      off = dataStart + padded(size);
      continue;
    }
    if (typeflag === "g") throw new ArchiveError("global pax headers are not allowed");
    if (typeflag !== "0" && typeflag !== "5") {
      const kind = typeflag === "1" ? "hardlink" : typeflag === "2" ? "symlink" : `type ${JSON.stringify(typeflag)}`;
      throw new ArchiveError(`entry at ${off}: a ${kind}; only regular files and directories (SPEC §3.1)`);
    }
    let raw = prefix ? `${prefix}/${name}` : name;
    if (pax?.has("path")) {
      const p = pax.get("path")!;
      if (!p.startsWith(raw)) throw new ArchiveError(`entry at ${off}: the pax path does not start with the header name`);
      raw = p;
    }
    const isDir = typeflag === "5";
    let path = raw.startsWith("./") ? raw.slice(2) : raw;
    if (path.endsWith("/")) {
      if (!isDir) throw new ArchiveError(`entry at ${off}: a regular file whose name ends in "/"`);
      path = path.slice(0, -1);
    }
    if (isDir && path === "" && raw.startsWith(".")) {
      // the archive root "./"
    } else if (!isArchivePath(path)) throw new ArchiveError(`entry at ${off}: ${JSON.stringify(raw)} is not a valid package path`);
    if (isDir && size !== 0) throw new ArchiveError(`entry at ${off}: a directory with data`);
    const key = path.replace(/[A-Z]/g, (c) => c.toLowerCase());
    if (path !== "") {
      const prev = folded.get(key);
      if (prev !== undefined) throw new ArchiveError(`duplicate path ${path}${prev !== path ? ` (also as ${prev})` : ""}`);
      folded.set(key, path);
    }
    entries.push({ path, type: isDir ? "dir" : "file", size, mode, uid, gid, mtime, offset: pax ? paxOffset : off });
    if (entries.length > MAX_ENTRIES) throw new ArchiveError(`more than ${MAX_ENTRIES} entries (SPEC §3.1)`);
    if (isDir) {
      if (path !== "") dirs.add(path);
    } else files.set(path, tar.slice(dataStart, dataEnd));
    pax = undefined;
    off = dataStart + padded(size);
  }
  if (!ended) throw new ArchiveError("no end-of-archive marker");
  for (const p of files.keys()) {
    const segs = p.split("/");
    for (let i = 1; i < segs.length; i++) {
      const d = segs.slice(0, i).join("/");
      if (files.has(d)) throw new ArchiveError(`${d} is both a file and a directory`);
      dirs.add(d);
    }
  }
  return { files, dirs, entries, tarBytes: tar.length };
}
