// SPDX-License-Identifier: MIT
/**
 * A deterministic DEFLATE (RFC 1951) encoder and a strict decoder, and the gzip (RFC 1952) member
 * around them.
 *
 * Why not `node:zlib`: the bytes zlib produces depend on the zlib build inside Node (Node has
 * shipped different zlib forks), so the same files could pack to different `.bpk` bytes on two
 * machines. This encoder is plain JavaScript with fixed parameters: the same input always gives
 * the same output, on every Node version. The catalog's release job rebuilds a submission and
 * compares hashes (SPEC §9.3), so that matters.
 *
 * The encoder: LZ77 over a 32 KiB window with hash chains (fixed chain limit) and one-step lazy
 * matching, then per block of at most 16,384 symbols the smallest of stored, fixed-Huffman and
 * dynamic-Huffman coding (length-limited codes by package-merge). The decoder is used to read
 * packages back: it reports exactly where the stream ends, so trailing bytes are detected.
 */

// ---------------------------------------------------------------------------------------------
// Tables (RFC 1951 §3.2.5)
// ---------------------------------------------------------------------------------------------

const LEN_BASE = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DIST_EXTRA = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
const CL_ORDER = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/** Length (3..258) → code index 0..28. */
const LEN_CODE = new Uint8Array(259);
for (let c = 0; c < 29; c++) {
  const top = c === 28 ? 258 : LEN_BASE[c]! + (1 << LEN_EXTRA[c]!) - 1;
  for (let l = LEN_BASE[c]!; l <= top && l <= 258; l++) LEN_CODE[l] = c;
}
LEN_CODE[258] = 28;

function distCode(d: number): number {
  let lo = 0;
  let hi = 29;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (DIST_BASE[mid]! <= d) lo = mid;
    else hi = mid - 1;
  }
  return lo;
}

const FIXED_LIT = new Uint8Array(288);
for (let i = 0; i < 288; i++) FIXED_LIT[i] = i < 144 ? 8 : i < 256 ? 9 : i < 280 ? 7 : 8;
const FIXED_DIST = new Uint8Array(30).fill(5);

// ---------------------------------------------------------------------------------------------
// CRC-32 (IEEE, as gzip uses it)
// ---------------------------------------------------------------------------------------------

const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c >>> 0;
  }
  return t;
})();

export function crc32(data: Uint8Array, crc = 0): number {
  let c = ~crc >>> 0;
  for (let i = 0; i < data.length; i++) c = CRC_TABLE[(c ^ data[i]!) & 0xff]! ^ (c >>> 8);
  return ~c >>> 0;
}

// ---------------------------------------------------------------------------------------------
// Huffman codes
// ---------------------------------------------------------------------------------------------

interface PmItem {
  w: number;
  leaf: number;
  a?: PmItem;
  b?: PmItem;
}

/**
 * Optimal code lengths with every length ≤ `maxLen` (package-merge). Symbols with frequency 0 get
 * length 0. Ties are broken by symbol index, so the result is deterministic. At least two symbols
 * must have a non-zero frequency.
 */
export function codeLengths(freqs: ArrayLike<number>, maxLen: number): Uint8Array {
  const n = freqs.length;
  const out = new Uint8Array(n);
  const leaves: PmItem[] = [];
  for (let i = 0; i < n; i++) if (freqs[i]! > 0) leaves.push({ w: freqs[i]!, leaf: i });
  if (leaves.length === 0) return out;
  if (leaves.length === 1) {
    out[leaves[0]!.leaf] = 1;
    return out;
  }
  leaves.sort((x, y) => x.w - y.w || x.leaf - y.leaf);
  let list: PmItem[] = leaves;
  for (let level = 1; level < maxLen; level++) {
    const packages: PmItem[] = [];
    for (let i = 0; i + 1 < list.length; i += 2) packages.push({ w: list[i]!.w + list[i + 1]!.w, leaf: -1, a: list[i]!, b: list[i + 1]! });
    // Merge, leaves first on equal weight (stable and deterministic).
    const merged: PmItem[] = [];
    let i = 0;
    let j = 0;
    while (i < leaves.length || j < packages.length) {
      if (j >= packages.length || (i < leaves.length && leaves[i]!.w <= packages[j]!.w)) merged.push(leaves[i++]!);
      else merged.push(packages[j++]!);
    }
    list = merged;
  }
  const take = 2 * leaves.length - 2;
  const stack: PmItem[] = list.slice(0, take);
  while (stack.length > 0) {
    const it = stack.pop()!;
    if (it.leaf >= 0) out[it.leaf]!++;
    else {
      stack.push(it.a!, it.b!);
    }
  }
  return out;
}

/** Canonical codes (bit-reversed for LSB-first output) from code lengths. */
function canonicalCodes(lengths: ArrayLike<number>): Uint16Array {
  const maxLen = 16;
  const blCount = new Uint16Array(maxLen);
  for (let i = 0; i < lengths.length; i++) if (lengths[i]) blCount[lengths[i]!]!++;
  const next = new Uint16Array(maxLen);
  let code = 0;
  for (let bits = 1; bits < maxLen; bits++) {
    code = (code + blCount[bits - 1]!) << 1;
    next[bits] = code;
  }
  const codes = new Uint16Array(lengths.length);
  for (let i = 0; i < lengths.length; i++) {
    const len = lengths[i]!;
    if (!len) continue;
    let c = next[len]!++;
    let r = 0;
    for (let k = 0; k < len; k++) {
      r = (r << 1) | (c & 1);
      c >>= 1;
    }
    codes[i] = r;
  }
  return codes;
}

// ---------------------------------------------------------------------------------------------
// Bit writer
// ---------------------------------------------------------------------------------------------

class BitWriter {
  private buf = new Uint8Array(1 << 16);
  private len = 0;
  private acc = 0;
  private nbits = 0;

  private ensure(extra: number): void {
    if (this.len + extra <= this.buf.length) return;
    let size = this.buf.length * 2;
    while (size < this.len + extra) size *= 2;
    const b = new Uint8Array(size);
    b.set(this.buf.subarray(0, this.len));
    this.buf = b;
  }

  bits(value: number, count: number): void {
    this.acc |= value << this.nbits;
    this.nbits += count;
    this.ensure(4);
    while (this.nbits >= 8) {
      this.buf[this.len++] = this.acc & 0xff;
      this.acc >>>= 8;
      this.nbits -= 8;
    }
  }

  align(): void {
    if (this.nbits > 0) this.bits(0, 8 - this.nbits);
  }

  bytes(data: Uint8Array): void {
    this.align();
    this.ensure(data.length);
    this.buf.set(data, this.len);
    this.len += data.length;
  }

  finish(): Uint8Array {
    this.align();
    return this.buf.slice(0, this.len);
  }
}

// ---------------------------------------------------------------------------------------------
// LZ77
// ---------------------------------------------------------------------------------------------

const WINDOW = 32768;
const HASH_BITS = 15;
const MAX_CHAIN = 128;
const NICE = 128;
const MIN_MATCH = 3;
const MAX_MATCH = 258;
const BLOCK_SYMBOLS = 16384;

/**
 * Tokens: a literal is `byte`, a match is `256 + length` paired with a distance in the parallel
 * array (0 for literals).
 */
function lz77(data: Uint8Array): { sym: Uint16Array; dist: Uint16Array; count: number } {
  const n = data.length;
  const sym = new Uint16Array(n + 1);
  const dist = new Uint16Array(n + 1);
  let count = 0;
  const head = new Int32Array(1 << HASH_BITS).fill(-1);
  const prev = new Int32Array(WINDOW).fill(-1);
  const hash = (p: number) => (((data[p]! << 10) ^ (data[p + 1]! << 5) ^ data[p + 2]!) & ((1 << HASH_BITS) - 1)) >>> 0;
  const insert = (p: number) => {
    if (p + MIN_MATCH > n) return;
    const h = hash(p);
    prev[p & (WINDOW - 1)] = head[h]!;
    head[h] = p;
  };
  const longest = (p: number): [number, number] => {
    if (p + MIN_MATCH > n) return [0, 0];
    let best = 0;
    let bestDist = 0;
    let cand = head[hash(p)]!;
    let chain = MAX_CHAIN;
    const limit = Math.min(MAX_MATCH, n - p);
    while (cand >= 0 && p - cand <= WINDOW && chain-- > 0) {
      if (cand < p && data[cand + best] === data[p + best]) {
        let l = 0;
        while (l < limit && data[cand + l] === data[p + l]) l++;
        if (l > best) {
          best = l;
          bestDist = p - cand;
          if (l >= NICE || l === limit) break;
        }
      }
      const nextCand = prev[cand & (WINDOW - 1)]!;
      if (nextCand >= cand) break;
      cand = nextCand;
    }
    return best >= MIN_MATCH ? [best, bestDist] : [0, 0];
  };
  let p = 0;
  while (p < n) {
    const [len, d] = longest(p);
    if (len >= MIN_MATCH) {
      // One-step lazy matching: a longer match at p + 1 wins over this one.
      insert(p);
      const [len2] = len < NICE && p + 1 < n ? longest(p + 1) : [0, 0];
      if (len2 > len) {
        sym[count] = data[p]!;
        dist[count++] = 0;
        p += 1;
        continue;
      }
      sym[count] = 256 + len;
      dist[count++] = d;
      for (let k = 1; k < len; k++) insert(p + k);
      p += len;
    } else {
      insert(p);
      sym[count] = data[p]!;
      dist[count++] = 0;
      p += 1;
    }
  }
  return { sym, dist, count };
}

// ---------------------------------------------------------------------------------------------
// Blocks
// ---------------------------------------------------------------------------------------------

interface ClCode {
  sym: number;
  extra: number;
  extraBits: number;
}

/** Run-length encodes code lengths with 16/17/18 (RFC 1951 §3.2.7). */
function rleLengths(lengths: Uint8Array): ClCode[] {
  const out: ClCode[] = [];
  let i = 0;
  while (i < lengths.length) {
    const v = lengths[i]!;
    let run = 1;
    while (i + run < lengths.length && lengths[i + run] === v) run++;
    if (v === 0 && run >= 3) {
      let left = run;
      while (left >= 3) {
        if (left >= 11) {
          const r = Math.min(left, 138);
          out.push({ sym: 18, extra: r - 11, extraBits: 7 });
          left -= r;
        } else {
          const r = Math.min(left, 10);
          out.push({ sym: 17, extra: r - 3, extraBits: 3 });
          left -= r;
        }
      }
      for (let k = 0; k < left; k++) out.push({ sym: 0, extra: 0, extraBits: 0 });
      i += run;
    } else if (v !== 0 && run >= 4) {
      out.push({ sym: v, extra: 0, extraBits: 0 });
      let left = run - 1;
      while (left >= 3) {
        const r = Math.min(left, 6);
        out.push({ sym: 16, extra: r - 3, extraBits: 2 });
        left -= r;
      }
      for (let k = 0; k < left; k++) out.push({ sym: v, extra: 0, extraBits: 0 });
      i += run;
    } else {
      out.push({ sym: v, extra: 0, extraBits: 0 });
      i += 1;
    }
  }
  return out;
}

function ensureTwo(freqs: Uint32Array): void {
  let used = 0;
  for (let i = 0; i < freqs.length; i++) if (freqs[i]) used++;
  for (let i = 0; used < 2 && i < freqs.length; i++) {
    if (!freqs[i]) {
      freqs[i] = 1;
      used++;
    }
  }
}

function writeBlock(w: BitWriter, data: Uint8Array, start: number, end: number, sym: Uint16Array, dist: Uint16Array, from: number, to: number, final: boolean): void {
  const litFreq = new Uint32Array(286);
  const distFreq = new Uint32Array(30);
  let extraBitsTotal = 0;
  for (let i = from; i < to; i++) {
    const s = sym[i]!;
    if (s < 256) litFreq[s]!++;
    else {
      const lc = LEN_CODE[s - 256]!;
      litFreq[257 + lc]!++;
      const dc = distCode(dist[i]!);
      distFreq[dc]!++;
      extraBitsTotal += LEN_EXTRA[lc]! + DIST_EXTRA[dc]!;
    }
  }
  litFreq[256] = 1;
  ensureTwo(litFreq);
  ensureTwo(distFreq);
  const litLen = codeLengths(litFreq, 15);
  const distLen = codeLengths(distFreq, 15);
  let hlit = 286;
  while (hlit > 257 && litLen[hlit - 1] === 0) hlit--;
  let hdist = 30;
  while (hdist > 1 && distLen[hdist - 1] === 0) hdist--;
  const all = new Uint8Array(hlit + hdist);
  all.set(litLen.subarray(0, hlit));
  all.set(distLen.subarray(0, hdist), hlit);
  const cl = rleLengths(all);
  const clFreq = new Uint32Array(19);
  for (const c of cl) clFreq[c.sym]!++;
  ensureTwo(clFreq);
  const clLen = codeLengths(clFreq, 7);
  let hclen = 19;
  while (hclen > 4 && clLen[CL_ORDER[hclen - 1]!] === 0) hclen--;

  // Exact sizes in bits of the three encodings (the tokens' real counts, not the ensureTwo padding).
  const cost = (lit: Uint8Array, dst: Uint8Array) => {
    let bits = extraBitsTotal + lit[256]!;
    for (let i = from; i < to; i++) {
      const s = sym[i]!;
      if (s < 256) bits += lit[s]!;
      else bits += lit[257 + LEN_CODE[s - 256]!]! + dst[distCode(dist[i]!)]!;
    }
    return bits;
  };
  let dynHeader = 5 + 5 + 4 + 3 * hclen;
  for (const c of cl) dynHeader += clLen[c.sym]! + c.extraBits;
  const dynBits = 3 + dynHeader + cost(litLen, distLen);
  const fixedBits = 3 + cost(FIXED_LIT, FIXED_DIST);
  const rawLen = end - start;
  const storedBlocks = Math.max(1, Math.ceil(rawLen / 65535));
  const storedBits = storedBlocks * (3 + 7 + 32) + rawLen * 8; // ≤ 7 bits of alignment each

  if (storedBits <= dynBits && storedBits <= fixedBits) {
    for (let b = 0; b < storedBlocks; b++) {
      const s = start + b * 65535;
      const e = Math.min(end, s + 65535);
      w.bits(final && b === storedBlocks - 1 ? 1 : 0, 1);
      w.bits(0, 2);
      w.align();
      const len = e - s;
      w.bits(len & 0xffff, 16);
      w.bits(~len & 0xffff, 16);
      w.bytes(data.subarray(s, e));
    }
    return;
  }
  const useFixed = fixedBits <= dynBits;
  const lit = useFixed ? FIXED_LIT : litLen;
  const dst = useFixed ? FIXED_DIST : distLen;
  w.bits(final ? 1 : 0, 1);
  w.bits(useFixed ? 1 : 2, 2);
  if (!useFixed) {
    w.bits(hlit - 257, 5);
    w.bits(hdist - 1, 5);
    w.bits(hclen - 4, 4);
    for (let i = 0; i < hclen; i++) w.bits(clLen[CL_ORDER[i]!]!, 3);
    const clCodes = canonicalCodes(clLen);
    for (const c of cl) {
      w.bits(clCodes[c.sym]!, clLen[c.sym]!);
      if (c.extraBits) w.bits(c.extra, c.extraBits);
    }
  }
  const litCodes = canonicalCodes(lit);
  const distCodes = canonicalCodes(dst);
  for (let i = from; i < to; i++) {
    const s = sym[i]!;
    if (s < 256) w.bits(litCodes[s]!, lit[s]!);
    else {
      const len = s - 256;
      const lc = LEN_CODE[len]!;
      w.bits(litCodes[257 + lc]!, lit[257 + lc]!);
      if (LEN_EXTRA[lc]) w.bits(len - LEN_BASE[lc]!, LEN_EXTRA[lc]!);
      const d = dist[i]!;
      const dc = distCode(d);
      w.bits(distCodes[dc]!, dst[dc]!);
      if (DIST_EXTRA[dc]) w.bits(d - DIST_BASE[dc]!, DIST_EXTRA[dc]!);
    }
  }
  w.bits(litCodes[256]!, lit[256]!);
}

/** Raw DEFLATE of `data`, deterministic for a given input. */
export function deflateRaw(data: Uint8Array): Uint8Array {
  const w = new BitWriter();
  const { sym, dist, count } = lz77(data);
  if (count === 0) {
    // Empty input: one final fixed block holding only end-of-block.
    w.bits(1, 1);
    w.bits(1, 2);
    w.bits(0, 7);
    return w.finish();
  }
  let pos = 0;
  for (let from = 0; from < count; from += BLOCK_SYMBOLS) {
    const to = Math.min(count, from + BLOCK_SYMBOLS);
    let span = 0;
    for (let i = from; i < to; i++) span += sym[i]! < 256 ? 1 : sym[i]! - 256;
    writeBlock(w, data, pos, pos + span, sym, dist, from, to, to === count);
    pos += span;
  }
  return w.finish();
}

// ---------------------------------------------------------------------------------------------
// Inflate (strict)
// ---------------------------------------------------------------------------------------------

export class InflateError extends Error {}

interface Decoder {
  /** count[len] and symbols sorted by code (canonical decoding, as in zlib's puff). */
  count: Uint16Array;
  symbol: Uint16Array;
}

function decoder(lengths: ArrayLike<number>, n: number): Decoder {
  const count = new Uint16Array(16);
  for (let i = 0; i < n; i++) count[lengths[i]!]!++;
  let left = 1;
  for (let len = 1; len < 16; len++) {
    left <<= 1;
    left -= count[len]!;
    if (left < 0) throw new InflateError("over-subscribed Huffman code");
  }
  const offs = new Uint16Array(16);
  for (let len = 1; len < 15; len++) offs[len + 1] = offs[len]! + count[len]!;
  const symbol = new Uint16Array(n);
  for (let i = 0; i < n; i++) if (lengths[i]) symbol[offs[lengths[i]!]!++] = i;
  return { count, symbol };
}

/**
 * Inflates one raw DEFLATE stream from `data` at `offset`. Returns the bytes and where the stream
 * ended (the byte after its last bit). Stops with an error past `maxOutput` bytes.
 */
export function inflateRaw(data: Uint8Array, offset = 0, maxOutput = 64 * 1024 * 1024): { out: Uint8Array; end: number } {
  let pos = offset;
  let bitbuf = 0;
  let bitcnt = 0;
  let out = new Uint8Array(Math.min(maxOutput, Math.max(1024, data.length * 4)));
  let outLen = 0;
  const need = (n: number): number => {
    while (bitcnt < n) {
      if (pos >= data.length) throw new InflateError("unexpected end of the compressed stream");
      bitbuf |= data[pos++]! << bitcnt;
      bitcnt += 8;
    }
    const v = bitbuf & ((1 << n) - 1);
    bitbuf >>>= n;
    bitcnt -= n;
    return v;
  };
  const grow = (extra: number) => {
    if (outLen + extra > maxOutput) throw new InflateError(`more than ${maxOutput} bytes after decompression`);
    if (outLen + extra <= out.length) return;
    let size = out.length * 2;
    while (size < outLen + extra) size *= 2;
    const b = new Uint8Array(Math.min(size, maxOutput));
    b.set(out.subarray(0, outLen));
    out = b;
  };
  const decode = (d: Decoder): number => {
    let code = 0;
    let first = 0;
    let index = 0;
    for (let len = 1; len < 16; len++) {
      code |= need(1);
      const c = d.count[len]!;
      if (code - c < first) return d.symbol[index + (code - first)]!;
      index += c;
      first += c;
      first <<= 1;
      code <<= 1;
    }
    throw new InflateError("invalid Huffman code");
  };
  const fixedLit = decoder(FIXED_LIT, 288);
  const fixedDist = decoder(FIXED_DIST, 30);
  let last = 0;
  do {
    last = need(1);
    const type = need(2);
    if (type === 0) {
      bitbuf = 0;
      bitcnt = 0;
      if (pos + 4 > data.length) throw new InflateError("unexpected end of a stored block");
      const len = data[pos]! | (data[pos + 1]! << 8);
      const nlen = data[pos + 2]! | (data[pos + 3]! << 8);
      if ((len ^ 0xffff) !== nlen) throw new InflateError("stored block length check failed");
      pos += 4;
      if (pos + len > data.length) throw new InflateError("unexpected end of a stored block");
      grow(len);
      out.set(data.subarray(pos, pos + len), outLen);
      outLen += len;
      pos += len;
      continue;
    }
    if (type === 3) throw new InflateError("invalid block type");
    let lit = fixedLit;
    let dst = fixedDist;
    if (type === 2) {
      const hlit = need(5) + 257;
      const hdist = need(5) + 1;
      const hclen = need(4) + 4;
      if (hlit > 286 || hdist > 30) throw new InflateError("bad code counts");
      const clLens = new Uint8Array(19);
      for (let i = 0; i < hclen; i++) clLens[CL_ORDER[i]!] = need(3);
      const cl = decoder(clLens, 19);
      const lens = new Uint8Array(hlit + hdist);
      let i = 0;
      while (i < hlit + hdist) {
        const s = decode(cl);
        if (s < 16) lens[i++] = s;
        else {
          let rep = 0;
          let val = 0;
          if (s === 16) {
            if (i === 0) throw new InflateError("repeat with no previous length");
            val = lens[i - 1]!;
            rep = 3 + need(2);
          } else if (s === 17) rep = 3 + need(3);
          else rep = 11 + need(7);
          if (i + rep > hlit + hdist) throw new InflateError("too many code lengths");
          lens.fill(val, i, i + rep);
          i += rep;
        }
      }
      if (lens[256] === 0) throw new InflateError("no end-of-block code");
      lit = decoder(lens.subarray(0, hlit), hlit);
      dst = decoder(lens.subarray(hlit), hdist);
    }
    for (;;) {
      const s = decode(lit);
      if (s < 256) {
        grow(1);
        out[outLen++] = s;
      } else if (s === 256) break;
      else {
        const lc = s - 257;
        if (lc >= 29) throw new InflateError("invalid length code");
        const len = LEN_BASE[lc]! + need(LEN_EXTRA[lc]!);
        const dc = decode(dst);
        if (dc >= 30) throw new InflateError("invalid distance code");
        const d = DIST_BASE[dc]! + need(DIST_EXTRA[dc]!);
        if (d > outLen) throw new InflateError("distance too far back");
        grow(len);
        for (let k = 0; k < len; k++) {
          out[outLen] = out[outLen - d]!;
          outLen++;
        }
      }
    }
  } while (!last);
  return { out: out.slice(0, outLen), end: pos };
}

// ---------------------------------------------------------------------------------------------
// gzip
// ---------------------------------------------------------------------------------------------

/**
 * The fixed member header: no name, no comment, no extra field, mtime 0, XFL 2 (maximum
 * compression), OS 255 (unknown). The same ten bytes bathys-store's own writer uses.
 */
export const GZIP_HEADER = Uint8Array.from([0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 2, 0xff]);

/** One deterministic gzip member. */
export function gzip(data: Uint8Array): Uint8Array {
  const body = deflateRaw(data);
  const out = new Uint8Array(GZIP_HEADER.length + body.length + 8);
  out.set(GZIP_HEADER, 0);
  out.set(body, GZIP_HEADER.length);
  const dv = new DataView(out.buffer);
  dv.setUint32(GZIP_HEADER.length + body.length, crc32(data), true);
  dv.setUint32(GZIP_HEADER.length + body.length + 4, data.length >>> 0, true);
  return out;
}

/**
 * Strict gunzip: exactly one member, no reserved flags, CRC-32 and ISIZE checked, nothing after
 * the member (bathys-store's rules), at most `maxOutput` bytes.
 */
export function gunzipStrict(data: Uint8Array, maxOutput = 64 * 1024 * 1024): Uint8Array {
  if (data.length < 18 || data[0] !== 0x1f || data[1] !== 0x8b) throw new InflateError("not a gzip file");
  if (data[2] !== 8) throw new InflateError("unknown gzip compression method");
  const flg = data[3]!;
  if (flg & 0xe0) throw new InflateError("reserved gzip flags are set");
  let pos = 10;
  if (flg & 4) {
    if (pos + 2 > data.length) throw new InflateError("truncated gzip extra field");
    pos += 2 + (data[pos]! | (data[pos + 1]! << 8));
  }
  for (const bit of [8, 16]) {
    if (flg & bit) {
      while (pos < data.length && data[pos] !== 0) pos++;
      pos++;
    }
  }
  if (flg & 2) pos += 2;
  if (pos > data.length) throw new InflateError("truncated gzip header");
  const { out, end } = inflateRaw(data, pos, maxOutput);
  if (end + 8 > data.length) throw new InflateError("truncated gzip trailer");
  const dv = new DataView(data.buffer, data.byteOffset, data.byteLength);
  if (dv.getUint32(end, true) !== crc32(out)) throw new InflateError("gzip CRC-32 mismatch");
  if (dv.getUint32(end + 4, true) !== out.length >>> 0) throw new InflateError("gzip ISIZE mismatch");
  if (end + 8 !== data.length) throw new InflateError(`${data.length - end - 8} bytes after the gzip member`);
  return out;
}
