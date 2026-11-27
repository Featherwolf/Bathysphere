// SPDX-License-Identifier: GPL-2.0-or-later
// Minimal, defensive ustar/pax reader and writer for .bpk packages (gzip-compressed tar, SPEC §3.1).
// The reader never touches the filesystem: entries are returned in memory so the review can see
// exactly what the store would extract, including entries the store must refuse.

import zlib from "node:zlib";

export interface TarEntry {
  /** Raw name from the archive (after pax/GNU long-name handling), not normalized. */
  name: string;
  type: "file" | "dir" | "symlink" | "hardlink" | "char" | "block" | "fifo" | "other";
  typeflag: string;
  size: number;
  mode: number;
  linkName: string;
  data: Buffer;
}

export interface TarReadResult {
  entries: TarEntry[];
  /** Structural problems (bad checksum, truncation, ...). Reading stops at the first fatal one. */
  errors: string[];
  /**
   * Constructs that tar implementations read differently (GNU tar, libarchive, Python's tarfile and
   * the Rust tar crate disagree on them), so what the review reads may not be what the store extracts.
   */
  ambiguities: string[];
  /** Set when the decompressed size exceeded the limit; entries are then incomplete. */
  tooLarge: boolean;
  uncompressedBytes: number;
}

const BLOCK = 512;

function cstr(buf: Buffer, off: number, len: number): string {
  const slice = buf.subarray(off, off + len);
  const nul = slice.indexOf(0);
  return slice.subarray(0, nul === -1 ? len : nul).toString("utf8");
}

function octal(buf: Buffer, off: number, len: number): number {
  const field = buf.subarray(off, off + len);
  // GNU base-256 encoding for large values.
  if (field.length > 0 && (field[0]! & 0x80) !== 0) {
    let v = 0;
    for (let i = 1; i < field.length; i++) v = v * 256 + field[i]!;
    return v;
  }
  const s = cstr(buf, off, len).trim();
  if (s === "") return 0;
  if (!/^[0-7]+$/.test(s)) return Number.NaN;
  return parseInt(s, 8);
}

function checksumOk(header: Buffer): boolean {
  const stored = octal(header, 148, 8);
  let sum = 0;
  for (let i = 0; i < BLOCK; i++) sum += i >= 148 && i < 156 ? 0x20 : header[i]!;
  return stored === sum;
}

function parsePax(data: Buffer): Record<string, string> {
  const out: Record<string, string> = {};
  let off = 0;
  while (off < data.length) {
    const sp = data.indexOf(0x20, off);
    if (sp === -1) break;
    const len = parseInt(data.subarray(off, sp).toString("ascii"), 10);
    if (!Number.isFinite(len) || len <= 0 || off + len > data.length) break;
    const rec = data.subarray(sp + 1, off + len - 1).toString("utf8");
    const eq = rec.indexOf("=");
    if (eq > 0) out[rec.slice(0, eq)] = rec.slice(eq + 1);
    off += len;
  }
  return out;
}

const TYPES: Record<string, TarEntry["type"]> = {
  "0": "file", "\0": "file", "": "file", "7": "file",
  "1": "hardlink", "2": "symlink", "3": "char", "4": "block", "5": "dir", "6": "fifo",
};

/** Parse an uncompressed tar archive held in memory. */
export function readTar(tar: Buffer, opts: { maxEntries?: number } = {}): Omit<TarReadResult, "tooLarge" | "uncompressedBytes"> {
  const maxEntries = opts.maxEntries ?? 100_000;
  const entries: TarEntry[] = [];
  const errors: string[] = [];
  const ambiguities: string[] = [];
  let off = 0;
  let pax: Record<string, string> = {};
  let gnuLongName: string | null = null;
  let gnuLongLink: string | null = null;
  let ended = false;
  while (off + BLOCK <= tar.length) {
    const header = tar.subarray(off, off + BLOCK);
    if (header.every((b) => b === 0)) {
      // End-of-archive marker. Readers that skip zero blocks (tar --ignore-zeros) would go on reading.
      ended = true;
      const rest = tar.subarray(off);
      if (rest.some((b) => b !== 0)) ambiguities.push(`data after the end-of-archive marker at offset ${off}; readers that skip zero blocks see more entries than the review`);
      break;
    }
    if (!checksumOk(header)) {
      errors.push(`bad tar header checksum at offset ${off}`);
      break;
    }
    const typeflag = String.fromCharCode(header[156]!).replace("\u0000", "\0");
    const size = octal(header, 124, 12);
    if (!Number.isFinite(size) || size < 0) {
      errors.push(`bad size field at offset ${off}`);
      break;
    }
    // A pax "size" record overrides the header's size field for the next entry (POSIX; GNU tar,
    // libarchive and Python's tarfile read that many data bytes). Use it, and flag any disagreement:
    // the Rust tar crate prefers a non-zero header size, so the two would split the stream differently.
    const isMeta = ["x", "g", "L", "K"].includes(typeflag);
    let dataSize = size;
    if (!isMeta && pax.size !== undefined) {
      const ps = /^\d+$/.test(pax.size) ? Number(pax.size) : Number.NaN;
      if (!Number.isSafeInteger(ps)) { errors.push(`bad pax size record ${JSON.stringify(pax.size).slice(0, 40)} at offset ${off}`); break; }
      if (ps !== size) ambiguities.push(`entry at offset ${off}: pax size ${ps} differs from the header size ${size}; tar readers disagree on where its data ends`);
      dataSize = ps;
    }
    const dataStart = off + BLOCK;
    const dataEnd = dataStart + dataSize;
    if (dataEnd > tar.length) {
      errors.push(`truncated archive: entry at offset ${off} needs ${dataSize} bytes`);
      break;
    }
    const data = tar.subarray(dataStart, dataEnd);
    off = dataStart + Math.ceil(dataSize / BLOCK) * BLOCK;

    if (typeflag === "x") { pax = { ...pax, ...parsePax(data) }; continue; }
    if (typeflag === "g") {
      // Python's tarfile applies global records to every later entry; GNU tar and tar-rs do not.
      const g = parsePax(data);
      const keys = Object.keys(g).filter((k) => /^(path|linkpath|size|uid|gid|uname|gname|GNU\.sparse\..*)$/.test(k));
      if (keys.length) ambiguities.push(`global pax header at offset ${off - BLOCK - Math.ceil(dataSize / BLOCK) * BLOCK} sets ${keys.join(", ")}; readers disagree whether it applies to later entries`);
      continue;
    }
    if (typeflag === "L") { gnuLongName = cstr(data, 0, data.length); continue; }
    if (typeflag === "K") { gnuLongLink = cstr(data, 0, data.length); continue; }

    // Only POSIX ustar ("ustar\0") has a name prefix at 345; GNU headers ("ustar  ") keep other fields
    // there and old (v7) headers have nothing. Readers that use the prefix regardless (Python) would
    // see a different name than GNU tar and tar-rs, so flag a non-empty prefix area in non-POSIX headers.
    const magicRaw = header.subarray(257, 263).toString("binary");
    const posix = magicRaw === "ustar\u0000";
    const prefix = posix ? cstr(header, 345, 155) : "";
    if (!posix && !(typeflag === "x" || typeflag === "g") && header.subarray(345, 500).some((b) => b !== 0)) {
      const gnuFields = magicRaw === "ustar " && header.subarray(345, 369).some((b) => b !== 0) && header.subarray(369, 500).every((b) => b === 0);
      if (!gnuFields || /[^0-7\0 ]/.test(header.subarray(345, 369).toString("binary"))) ambiguities.push(`entry ${JSON.stringify(cstr(header, 0, 100)).slice(0, 80)} at offset ${off - BLOCK - Math.ceil(dataSize / BLOCK) * BLOCK}: non-POSIX header with data in the ustar prefix area; readers disagree on its name`);
    }
    let name = cstr(header, 0, 100);
    if (prefix) name = `${prefix}/${name}`;
    if (gnuLongName !== null) name = gnuLongName;
    if (pax.path !== undefined) name = pax.path;
    let linkName = cstr(header, 157, 100);
    if (gnuLongLink !== null) linkName = gnuLongLink;
    if (pax.linkpath !== undefined) linkName = pax.linkpath;
    const realSize = dataSize;
    if (Object.keys(pax).some((k) => k.startsWith("GNU.sparse."))) ambiguities.push(`entry ${JSON.stringify(name).slice(0, 80)} is a GNU sparse file; readers that do not expand sparse maps see different content`);
    pax = {};
    gnuLongName = null;
    gnuLongLink = null;

    entries.push({
      name,
      type: TYPES[typeflag] ?? "other",
      typeflag,
      size: realSize,
      mode: octal(header, 100, 8) || 0,
      linkName,
      data: TYPES[typeflag] === "file" ? Buffer.from(data) : Buffer.alloc(0),
    });
    if (entries.length > maxEntries) {
      errors.push(`more than ${maxEntries} entries; stopped reading`);
      break;
    }
  }
  if (!ended && off < tar.length && errors.length === 0) {
    const rest = tar.subarray(off);
    if (rest.some((b) => b !== 0)) ambiguities.push(`${rest.length} trailing bytes that are not a full tar block`);
  }
  return { entries, errors, ambiguities };
}

/**
 * Number of gzip members and whether non-zero bytes follow the last one. Node's gunzip reads every
 * member of a concatenated stream; Rust's flate2 GzDecoder (and others) stop after the first, so a
 * second member is content one reader sees and another does not.
 */
export function gzipMembers(gz: Buffer, maxBytes: number): { members: number; trailing: boolean } | null {
  let off = 0;
  let members = 0;
  while (off < gz.length) {
    if (gz.length - off < 18 || gz[off] !== 0x1f || gz[off + 1] !== 0x8b || gz[off + 2] !== 8) {
      return { members, trailing: gz.subarray(off).some((b) => b !== 0) };
    }
    const flg = gz[off + 3]!;
    let p = off + 10;
    if (flg & 4) { if (p + 2 > gz.length) return null; p += 2 + gz.readUInt16LE(p); }
    if (flg & 8) { while (p < gz.length && gz[p] !== 0) p++; p++; }
    if (flg & 16) { while (p < gz.length && gz[p] !== 0) p++; p++; }
    if (flg & 2) p += 2;
    if (p >= gz.length) return null;
    let consumed: number;
    try {
      const r = zlib.inflateRawSync(gz.subarray(p), { info: true, maxOutputLength: maxBytes + 1 }) as unknown as { engine: { bytesWritten: number } };
      consumed = r.engine.bytesWritten;
    } catch {
      return null; // too large or corrupt: reported by readBpk
    }
    members++;
    off = p + consumed + 8;
  }
  return { members, trailing: false };
}

/**
 * Decompress (gzip) and parse a .bpk. Decompression stops after `maxBytes` (SPEC §3.1: 50 MB
 * uncompressed), so a gzip bomb cannot exhaust memory; what was read up to the limit is still parsed.
 */
export async function readBpk(gz: Buffer, maxBytes: number): Promise<TarReadResult> {
  const chunks: Buffer[] = [];
  let total = 0;
  let tooLarge = false;
  const error = await new Promise<string | null>((resolve) => {
    const gunzip = zlib.createGunzip();
    gunzip.on("data", (chunk: Buffer) => {
      if (tooLarge) return;
      const room = maxBytes - total;
      if (chunk.length > room) {
        if (room > 0) chunks.push(chunk.subarray(0, room));
        total = maxBytes;
        tooLarge = true;
        gunzip.destroy();
        resolve(null);
        return;
      }
      chunks.push(chunk);
      total += chunk.length;
    });
    gunzip.on("end", () => resolve(null));
    gunzip.on("error", (e) => resolve(tooLarge ? null : `not a valid gzip stream: ${e.message}`));
    gunzip.on("close", () => resolve(null));
    gunzip.end(gz);
  });
  const tar = Buffer.concat(chunks, total);
  if (error && tar.length === 0) return { entries: [], errors: [error], ambiguities: [], tooLarge: false, uncompressedBytes: 0 };
  const r = readTar(tar);
  if (error) r.errors.push(error);
  if (!tooLarge && !error) {
    const gm = gzipMembers(gz, maxBytes);
    if (gm && gm.members > 1) r.ambiguities.push(`${gm.members} concatenated gzip members; decoders that stop after the first member see only part of the package`);
    if (gm?.trailing) r.ambiguities.push("bytes after the end of the gzip stream");
  }
  return { ...r, tooLarge, uncompressedBytes: total };
}

// ---------------------------------------------------------------------------------------------
// Writer (used by tests and fixtures to build .bpk files; also handy for packing fixture dirs).

export interface TarWriteEntry {
  name: string;
  type?: "file" | "dir" | "symlink" | "hardlink";
  data?: Buffer | string;
  linkName?: string;
  mode?: number;
}

function writeOctal(buf: Buffer, off: number, len: number, value: number): void {
  const s = value.toString(8).padStart(len - 1, "0");
  buf.write(s.slice(-(len - 1)), off, len - 1, "ascii");
  buf[off + len - 1] = 0;
}

function header(name: string, typeflag: string, size: number, mode: number, linkName: string): Buffer {
  const h = Buffer.alloc(BLOCK);
  let base = name;
  let prefix = "";
  if (Buffer.byteLength(name) > 100) {
    const cut = name.lastIndexOf("/", 155);
    if (cut <= 0 || Buffer.byteLength(name.slice(cut + 1)) > 100) throw new Error(`tar name too long: ${name}`);
    prefix = name.slice(0, cut);
    base = name.slice(cut + 1);
  }
  h.write(base, 0, 100, "utf8");
  writeOctal(h, 100, 8, mode);
  writeOctal(h, 108, 8, 0);
  writeOctal(h, 116, 8, 0);
  writeOctal(h, 124, 12, size);
  writeOctal(h, 136, 12, 0);
  h.fill(0x20, 148, 156);
  h.write(typeflag, 156, 1, "ascii");
  h.write(linkName, 157, 100, "utf8");
  h.write("ustar\u0000", 257, 6, "binary");
  h.write("00", 263, 2, "ascii");
  h.write(prefix, 345, 155, "utf8");
  let sum = 0;
  for (let i = 0; i < BLOCK; i++) sum += h[i]!;
  h.write(sum.toString(8).padStart(6, "0") + "\u0000 ", 148, 8, "binary");
  return h;
}

export function writeTar(entries: TarWriteEntry[]): Buffer {
  const parts: Buffer[] = [];
  for (const e of entries) {
    const type = e.type ?? "file";
    const data = type === "file" ? (typeof e.data === "string" ? Buffer.from(e.data, "utf8") : e.data ?? Buffer.alloc(0)) : Buffer.alloc(0);
    const flag = { file: "0", dir: "5", symlink: "2", hardlink: "1" }[type];
    parts.push(header(e.name, flag, data.length, e.mode ?? (type === "dir" ? 0o755 : 0o644), e.linkName ?? ""));
    if (data.length) {
      parts.push(data);
      const pad = (BLOCK - (data.length % BLOCK)) % BLOCK;
      if (pad) parts.push(Buffer.alloc(pad));
    }
  }
  parts.push(Buffer.alloc(BLOCK * 2));
  return Buffer.concat(parts);
}

export function writeBpk(entries: TarWriteEntry[]): Buffer {
  return zlib.gzipSync(writeTar(entries), { level: 9 });
}
