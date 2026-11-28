// SPDX-License-Identifier: GPL-2.0-or-later
// A reader for the Rust `regex` crate syntax (regex-syntax), for `launchOptions.vars[].values`
// (SPEC §3.2). hostd compiles `^(?:` + values + `)$` with `RegexBuilder::size_limit(1 MiB)`; a
// pattern that does not compile invalidates the manifest. JavaScript's RegExp accepts patterns Rust
// refuses (look-around, backreferences) and vice versa, so the review parses the Rust syntax itself:
//
// - `error`: what regex-syntax refuses (look-around, backreferences, unknown escapes and flags,
//   bad repetitions and classes, unbalanced groups);
// - `sizeBytes`: an estimate of the compiled NFA size (a cost per literal, class, capture, union
//   and repetition, multiplied through counted repetitions, with measured costs for every Unicode
//   class, src/unicode-props.ts), calibrated against bathys-proto compiled to wasm. It is a model:
//   unions of Unicode classes and alternations can be off by a factor of 2 to 5 in either
//   direction (a union of interleaved classes such as [\p{Lu}\p{Ll}] compiles far smaller than
//   its parts); when the wasm validator is available (manifest.ts, BATHYS_PROTO_WASM) its verdict
//   replaces the estimate and the built-in parse;
// - `outside`: a character outside `[A-Za-z0-9_.,:=+@^-]` that some atom can match (SPEC §3.2:
//   "tools/review rejects a values regex that can match any character outside that set"). Rust's
//   `\d`, `\w`, `\s` and `.` are Unicode-aware, and `(?i)` adds the simple case folds of `k`
//   (U+212A KELVIN SIGN) and `s` (U+017F LONG S), so those count as matching outside the set;
// - `broad`: the pattern accepts arbitrarily long values from a wide class (review advisory).

import { unicodeClass, unicodeClassCost } from "./unicode-props.js";

/** The characters a launch-option value may contain (§3.2). */
export const LAUNCH_VALUE_CHARS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_.,:=+@^-";

/** Size limit hostd compiles `values` with. */
export const VALUES_SIZE_LIMIT = 1024 * 1024;

// ---- character sets: 128 ASCII bits plus what non-ASCII part the set may have
const NONE = 0, SOME = 1, ALL = 2;
interface CSet { a: bigint; n: 0 | 1 | 2 }
const FULL = (1n << 128n) - 1n;
const bit = (c: number) => 1n << BigInt(c);
const range = (lo: number, hi: number): bigint => { let b = 0n; for (let c = lo; c <= Math.min(hi, 127); c++) b |= bit(c); return b; };
/**
 * `u`: estimated compiled cost of the set's Unicode members as [positive, negated] (null when the
 * set has none and is costed by its ASCII ranges).
 */
interface CSetU extends CSet { u?: [number, number] | null }
const set = (a: bigint, n: 0 | 1 | 2 = NONE, u: [number, number] | null = null): CSetU => ({ a, n, u });
/** Union of Unicode class costs: the largest, plus half of the rest (measured unions fall between max and sum). */
const ucombine = (xs: ([number, number] | null | undefined)[]): [number, number] | null => {
  const c = xs.filter((x): x is [number, number] => !!x);
  if (!c.length) return null;
  const f = (i: 0 | 1) => { const v = c.map((x) => x[i]); const m = Math.max(...v); return Math.round(m + (v.reduce((a, b) => a + b, 0) - m) / 2); };
  return [f(0), f(1)];
};
const ug = (x: CSet) => (x as CSetU).u;
const union = (x: CSet, y: CSet): CSetU => set(x.a | y.a, Math.max(x.n, y.n) as 0 | 1 | 2, ucombine([ug(x), ug(y)]));
const inter = (x: CSet, y: CSet): CSetU => set(x.a & y.a, (x.n === NONE || y.n === NONE ? NONE : x.n === ALL ? y.n : y.n === ALL ? x.n : SOME) as 0 | 1 | 2, ucombine([ug(x), ug(y)]));
const minus = (x: CSet, y: CSet): CSetU => set(x.a & ~y.a & FULL, (y.n === ALL || x.n === NONE ? NONE : y.n === NONE ? x.n : SOME) as 0 | 1 | 2, ucombine([ug(x), ug(y)]));
const negate = (x: CSet): CSetU => { const u = ug(x); return set(~x.a & FULL, (x.n === NONE ? ALL : x.n === ALL ? NONE : SOME) as 0 | 1 | 2, u ? [u[1], u[0]] : null); };
const symdiff = (x: CSet, y: CSet): CSet => union(minus(x, y), minus(y, x));
const popcount = (b: bigint) => { let n = 0; while (b) { b &= b - 1n; n++; } return n; };
/** Number of maximal ranges in the ASCII part (what the compiled class costs). */
function asciiRanges(b: bigint): number {
  let n = 0, inRun = false;
  for (let c = 0; c < 128; c++) { const on = (b >> BigInt(c)) & 1n; if (on && !inRun) n++; inRun = !!on; }
  return n;
}

const DIGIT = range(0x30, 0x39), UPPER = range(0x41, 0x5a), LOWER = range(0x61, 0x7a);
const WORD = DIGIT | UPPER | LOWER | bit(0x5f);
const SPACE = bit(9) | bit(10) | bit(11) | bit(12) | bit(13) | bit(32);
const ASCII_CLASSES: Record<string, bigint> = {
  alnum: DIGIT | UPPER | LOWER, alpha: UPPER | LOWER, ascii: FULL, blank: bit(9) | bit(32), cntrl: range(0, 31) | bit(127), digit: DIGIT,
  graph: range(0x21, 0x7e), lower: LOWER, print: range(0x20, 0x7e), punct: range(0x21, 0x2f) | range(0x3a, 0x40) | range(0x5b, 0x60) | range(0x7b, 0x7e),
  space: SPACE, upper: UPPER, word: WORD, xdigit: DIGIT | range(0x41, 0x46) | range(0x61, 0x66),
};
const ALLOWED = [...LAUNCH_VALUE_CHARS].reduce((b, c) => b | bit(c.charCodeAt(0)), 0n);

// Calibrated byte costs (see the file comment): a literal byte 16 (36 directly in an alternation
// branch), a class 32 + 8 per ASCII range, a capture 32, an alternation of k branches 52 - 28k
// (single-character branches merge into one class), a repetition 24; Unicode classes measured on
// the wasm build ([positive, negated]; \p classes in src/unicode-props.ts).
const COST = {
  lit: 16, altLit: 36, cls: 32, clsRange: 8, capture: 32, altBase: 52, altBranch: -28, rep: 24, opt: 40, look: 16, dot: 520, negated: 520, unicodeLit: 32,
  word: [27232, 25264] as [number, number], digit: [2706, 6787] as [number, number], space: [360, 1012] as [number, number],
  unicodeProp: 23300, unicodeSome: 3000, foldKS: 124, foldExtra: 88,
};

type Node =
  | { t: "set"; s: CSet; cost: number }
  | { t: "look" }
  | { t: "flags" }
  | { t: "cat"; items: Node[] }
  | { t: "alt"; items: Node[] }
  | { t: "group"; capture: boolean; inner: Node }
  | { t: "rep"; min: number; max: number; inner: Node };

interface Flags { i: boolean; s: boolean; u: boolean; x: boolean }

class ParseError extends Error {}

class Parser {
  i = 0;
  /** Capture group names seen so far (regex-syntax refuses a duplicate). */
  private readonly names = new Set<string>();
  constructor(private readonly p: string) {}
  private peek(k = 0): string | undefined { return this.p[this.i + k]; }
  private eat(s: string): boolean { if (this.p.startsWith(s, this.i)) { this.i += s.length; return true; } return false; }
  private fail(msg: string): never { throw new ParseError(msg); }

  parse(): Node {
    const n = this.alternation({ i: false, s: false, u: true, x: false }, 0);
    if (this.i < this.p.length) this.fail("unopened group");
    return n;
  }

  private skipX(f: Flags): void {
    if (!f.x) return;
    for (;;) {
      const c = this.peek();
      if (c === " " || c === "\t" || c === "\n" || c === "\r") this.i++;
      else if (c === "#") { while (this.i < this.p.length && this.p[this.i] !== "\n") this.i++; }
      else return;
    }
  }

  private alternation(f: Flags, depth: number): Node {
    if (depth > 250) this.fail("exceeds the nesting limit");
    const branches: Node[] = [];
    let items: Node[] = [];
    let flags = { ...f };
    for (;;) {
      this.skipX(flags);
      const c = this.peek();
      if (c === undefined || c === ")") break;
      if (c === "|") { this.i++; branches.push({ t: "cat", items }); items = []; continue; }
      if (c === "*" || c === "+" || c === "?" || c === "{") {
        const last = items[items.length - 1];
        if (!last || last.t === "flags") this.fail("repetition operator missing expression");
        const rep = this.repetition();
        items[items.length - 1] = { t: "rep", min: rep.min, max: rep.max, inner: last! };
        continue;
      }
      if (c === "(") {
        this.i++;
        if (this.eat("?")) {
          if (this.p.startsWith("=", this.i) || this.p.startsWith("!", this.i) || this.p.startsWith("<=", this.i) || this.p.startsWith("<!", this.i)) this.fail("look-around, including look-ahead and look-behind, is not supported");
          const named = this.eat("P<") || this.eat("<");
          if (named) {
            const m = /^[_A-Za-z][_A-Za-z0-9.[\]]*/.exec(this.p.slice(this.i));
            if (!m) this.fail("invalid capture group name");
            this.i += m[0].length;
            if (!this.eat(">")) this.fail("invalid capture group name");
            if (this.names.has(m[0])) this.fail("duplicate capture group name");
            this.names.add(m[0]);
            const inner = this.alternation(flags, depth + 1);
            if (!this.eat(")")) this.fail("unclosed group");
            items.push({ t: "group", capture: true, inner });
            continue;
          }
          // flags: (?flags) or (?flags:...)
          const nf = { ...flags };
          let neg = false, any = false;
          for (;;) {
            const ch = this.peek();
            if (ch === undefined) this.fail("unclosed group");
            if (ch === ":" || ch === ")") break;
            if (ch === "-") { if (neg) this.fail("repeated negation"); neg = true; this.i++; continue; }
            if (!"imsUuxR".includes(ch)) this.fail("unrecognized flag");
            if (ch === "i") nf.i = !neg; else if (ch === "s") nf.s = !neg; else if (ch === "u") nf.u = !neg; else if (ch === "x") nf.x = !neg;
            any = true;
            this.i++;
          }
          if (neg && !any) this.fail("expected flag after negation");
          if (!any && this.peek() === ")") this.fail("empty flag group");
          if (this.eat(")")) { flags = nf; items.push({ t: "flags" }); continue; }
          this.i++; // ':'
          const inner = this.alternation(nf, depth + 1);
          if (!this.eat(")")) this.fail("unclosed group");
          items.push({ t: "group", capture: false, inner });
          continue;
        }
        const inner = this.alternation(flags, depth + 1);
        if (!this.eat(")")) this.fail("unclosed group");
        items.push({ t: "group", capture: true, inner });
        continue;
      }
      if (c === "[") { items.push(this.bracket(flags)); continue; }
      if (c === "^" || c === "$") { this.i++; items.push({ t: "look" }); continue; }
      if (c === ".") {
        this.i++;
        // In non-Unicode mode `.` matches any byte, which regex-syntax refuses (the regex must match UTF-8).
        if (!flags.u) this.fail("pattern can match invalid UTF-8");
        items.push({ t: "set", s: flags.s ? set(FULL, ALL) : set(FULL & ~bit(10), ALL), cost: COST.dot });
        continue;
      }
      if (c === "\\") { items.push(this.escape(flags, false)); continue; }
      this.i++;
      items.push(this.literal(c.charCodeAt(0), flags));
    }
    branches.push({ t: "cat", items });
    return branches.length === 1 ? branches[0]! : { t: "alt", items: branches };
  }

  private repetition(): { min: number; max: number } {
    const c = this.peek()!;
    let min = 0, max = Infinity;
    if (c === "*") this.i++;
    else if (c === "+") { this.i++; min = 1; }
    else if (c === "?") { this.i++; max = 1; }
    else {
      // regex-syntax parse_decimal skips whitespace around each number: `{1, 2}` and `{ 1,3 }` are valid.
      const m = /^\{\s*(\d+)\s*(?:(,)(?:\s*(\d+)\s*)?)?\}/.exec(this.p.slice(this.i));
      if (!m) this.fail("repetition quantifier expects a valid decimal");
      this.i += m[0].length;
      min = Number(m[1]);
      max = m[2] ? (m[3] ? Number(m[3]) : Infinity) : min;
      if (min > max) this.fail("invalid repetition count range, the start must be <= the end");
      if (min > 1_000_000 || (Number.isFinite(max) && max > 1_000_000)) this.fail("repetition count exceeds the limit");
    }
    this.eat("?"); // lazy
    return { min, max };
  }

  /** Is `\xHH` (two hex digits, no braces) the escape that ends at the current position? regex-syntax treats only it as a byte. */
  private fixedHexByte(start: number): boolean {
    return /^\\x[0-9A-Fa-f]{2}$/.test(this.p.slice(start, this.i));
  }

  private literal(cp: number, f: Flags): Node {
    if (cp > 127) return { t: "set", s: set(0n, SOME), cost: COST.unicodeLit };
    let a = bit(cp), n: 0 | 1 = NONE;
    if (f.i) {
      if (cp >= 0x41 && cp <= 0x5a) a |= bit(cp + 32);
      else if (cp >= 0x61 && cp <= 0x7a) a |= bit(cp - 32);
      const lower = cp | 0x20;
      if (f.u && (lower === 0x6b || lower === 0x73) && (cp >= 0x41 && cp <= 0x7a)) n = SOME;
    }
    const ranges = asciiRanges(a);
    const cost = n === SOME ? COST.foldKS : ranges === 1 && popcount(a) === 1 ? COST.lit : COST.cls + COST.clsRange * ranges;
    return { t: "set", s: set(a, n), cost };
  }

  /** An escape outside or inside a class. Inside a class, zero-width escapes are errors. */
  private escape(f: Flags, inClass: boolean): Node {
    const start = this.i;
    this.i++; // backslash
    const c = this.peek();
    if (c === undefined) this.fail("incomplete escape sequence");
    this.i++;
    const perl = (ascii: bigint, u: [number, number], negated: boolean): Node => {
      if (!f.u) {
        // A negated Perl class in non-Unicode mode matches bytes >= 0x80: regex-syntax refuses it as
        // invalid UTF-8 on its own, even inside a class that would negate it back.
        if (negated) this.fail("pattern can match invalid UTF-8");
        const s = negated ? negate(set(ascii)) : set(ascii);
        return { t: "set", s, cost: negated ? COST.negated : COST.cls + COST.clsRange * asciiRanges(ascii) };
      }
      const s = set(ascii, SOME, u);
      return negated ? { t: "set", s: negate(s), cost: u[1] } : { t: "set", s, cost: u[0] };
    };
    switch (c) {
      case "d": return perl(DIGIT, COST.digit, false);
      case "w": return perl(WORD, COST.word, false);
      case "s": return perl(SPACE, COST.space, false);
      case "D": return perl(DIGIT, COST.digit, true);
      case "W": return perl(WORD, COST.word, true);
      case "S": return perl(SPACE, COST.space, true);
      case "p": case "P": {
        if (!f.u) this.fail("Unicode not allowed here");
        let body: string, oneLetter = false;
        if (this.peek() === "{") {
          const end = this.p.indexOf("}", this.i);
          if (end === -1) this.fail("unclosed Unicode class");
          body = this.p.slice(this.i + 1, end);
          this.i = end + 1;
        } else {
          const l = this.peek();
          if (l === undefined) this.fail("incomplete escape sequence");
          if (l === "\\") this.fail("invalid Unicode character class");
          body = l;
          oneLetter = true;
          this.i++;
        }
        const q = unicodeClass(body, c === "P", oneLetter);
        if ("error" in q) this.fail(q.error);
        const pos = unicodeClassCost(q.key, false) ?? COST.unicodeProp, neg = unicodeClassCost(q.key, true) ?? COST.unicodeProp;
        const ascii = q.key === "b:ASCII_Hex_Digit" ? ASCII_CLASSES.xdigit! : null;
        const s0 = q.key === "gc:ASCII" ? set(FULL, NONE, [pos, neg]) : ascii !== null ? set(ascii, NONE, [pos, neg]) : set(FULL, SOME, [pos, neg]);
        return { t: "set", s: q.negated ? negate(s0) : s0, cost: q.negated ? neg : pos };
      }
      case "b": case "B": case "A": case "z": case "<": case ">": {
        if (inClass) this.fail("unrecognized escape sequence");
        if (c === "b" && this.peek() === "{") {
          // `\b{start}` and friends; `\b{1,2}` is a word boundary repeated (regex-syntax only reads a
          // special word boundary when the braces start with a letter or "-").
          if (/^\{\s*[A-Za-z-]/.test(this.p.slice(this.i))) {
            const m = /^\{(start|end|start-half|end-half)\}/.exec(this.p.slice(this.i));
            if (!m) this.fail("unrecognized word boundary");
            this.i += m[0].length;
          }
        }
        return { t: "look" };
      }
      case "n": return this.literal(10, f);
      case "t": return this.literal(9, f);
      case "r": return this.literal(13, f);
      case "f": return this.literal(12, f);
      case "v": return this.literal(11, f);
      case "a": return this.literal(7, f);
      case "x": case "u": case "U": {
        let hex: string;
        if (this.peek() === "{") {
          const end = this.p.indexOf("}", this.i);
          if (end === -1) this.fail("unclosed hex escape");
          hex = this.p.slice(this.i + 1, end);
          this.i = end + 1;
        } else {
          const len = c === "x" ? 2 : c === "u" ? 4 : 8;
          hex = this.p.slice(this.i, this.i + len);
          if (hex.length !== len) this.fail("incomplete hex escape");
          this.i += len;
        }
        if (!/^[0-9A-Fa-f]{1,8}$/.test(hex)) this.fail("invalid hexadecimal digit");
        const cp = parseInt(hex, 16);
        if (cp > 0x10ffff || (cp >= 0xd800 && cp <= 0xdfff)) this.fail("invalid Unicode scalar value");
        // Non-Unicode mode: `\xHH` above 0x7F is a byte (invalid UTF-8); a braced or \u escape is a
        // character, allowed as a literal but not inside a (byte) class.
        if (!f.u && cp > 127 && this.fixedHexByte(start)) this.fail("pattern can match invalid UTF-8");
        if (!f.u && cp > 127 && inClass) this.fail("Unicode not allowed here");
        return this.literal(cp, f);
      }
    }
    if (/[0-9]/.test(c)) this.fail("backreferences are not supported");
    if (/[A-Za-z]/.test(c) || c.charCodeAt(0) > 127) this.fail("unrecognized escape sequence");
    // Any other ASCII punctuation or space may be escaped (regex-syntax "superfluous escapes").
    return this.literal(c.charCodeAt(0), f);
  }

  /** `[...]` with ranges, nested classes, ASCII classes and `&&`, `--`, `~~`. */
  private bracket(f: Flags): Node {
    const s = this.classBody(f, 0);
    let out: CSetU = s;
    if (f.i) out = { ...foldClass(out, f.u), u: (s as CSetU).u ?? null };
    // In non-Unicode mode a class is a byte class: matching a byte >= 0x80 is invalid UTF-8.
    if (!f.u && out.n !== NONE) this.fail("pattern can match invalid UTF-8");
    const ranges = COST.cls + COST.clsRange * Math.max(1, asciiRanges(out.a));
    const u = out.u;
    const cost = u ? Math.max(u[0], ranges) : out.n === ALL ? COST.negated : out.n === SOME ? (s.n === NONE ? ranges + COST.foldExtra : COST.unicodeSome) : ranges;
    return { t: "set", s: out, cost };
  }

  private classBody(f: Flags, depth: number): CSet {
    if (depth > 64) this.fail("exceeds the nesting limit");
    this.i++; // '['
    // (?x) skips whitespace and #-comments inside classes too (regex-syntax bump_space).
    const skip = () => this.skipX(f);
    skip();
    const negated = this.eat("^");
    if (negated) skip();
    let acc: CSet | null = null;
    let op: "&&" | "--" | "~~" | null = null;
    let cur: CSet = set(0n);
    let first = true;
    const apply = () => {
      if (acc === null) acc = cur;
      else if (op === "&&") acc = inter(acc, cur);
      else if (op === "--") acc = minus(acc, cur);
      else if (op === "~~") acc = symdiff(acc, cur);
      cur = set(0n);
    };
    for (;;) {
      if (!first) skip();
      const c = this.peek();
      if (c === undefined) this.fail("unclosed character class");
      if (c === "]" && !first) { this.i++; break; }
      first = false;
      if (this.p.startsWith("&&", this.i) || this.p.startsWith("--", this.i) || this.p.startsWith("~~", this.i)) {
        const o = this.p.slice(this.i, this.i + 2) as "&&" | "--" | "~~";
        // A leading "-" is a literal; "--" after an item is the difference operator.
        if (!(o === "--" && cur.a === 0n && cur.n === NONE && acc === null)) {
          this.i += 2;
          apply();
          op = o;
          continue;
        }
      }
      if (c === "[") {
        const m = /^\[:(\^)?([a-z]+):\]/.exec(this.p.slice(this.i));
        const cls = m ? ASCII_CLASSES[m[2]!] : undefined;
        if (m && cls !== undefined) {
          this.i += m[0].length;
          // Non-Unicode mode: a negated ASCII class is a byte class with bytes >= 0x80 (refused on its own).
          if (m[1] && !f.u) this.fail("pattern can match invalid UTF-8");
          cur = union(cur, m[1] ? set(~cls & FULL, ALL) : set(cls));
          continue;
        }
        cur = union(cur, this.classBody(f, depth + 1));
        continue;
      }
      const item = this.classAtom(f);
      // range? (in (?x) mode, whitespace may surround the "-")
      const save = this.i;
      skip();
      let isRange = false;
      if (this.peek() === "-" && !this.p.startsWith("--", this.i)) {
        const at = this.i;
        this.i++;
        skip();
        isRange = this.peek() !== "]" && this.peek() !== undefined;
        this.i = isRange ? this.i : at;
      }
      if (!isRange) this.i = save;
      if (isRange) {
        if (item.cp === null) this.fail("invalid range boundary, must be a literal");
        const hi = this.classAtom(f);
        if (hi.cp === null) this.fail("invalid range boundary, must be a literal");
        if (item.cp > hi.cp) this.fail("invalid character class range, the start must be <= the end");
        const nonAscii = hi.cp > 127;
        cur = union(cur, set(range(item.cp, hi.cp), nonAscii ? SOME : NONE, nonAscii ? [COST.cls + 448, COST.cls + 448] : null));
        continue;
      }
      cur = union(cur, item.s);
    }
    apply();
    const res = acc ?? set(0n);
    const out = negated ? negate(res) : res;
    // Non-Unicode mode: each bracket, nested ones included, is a byte class checked on its own.
    if (!f.u && out.n !== NONE) this.fail("pattern can match invalid UTF-8");
    return out;
  }

  private classAtom(f: Flags): { cp: number | null; s: CSet } {
    const c = this.peek()!;
    if (c === "\\") {
      const before = this.i;
      const n = this.escape(f, true);
      if (n.t !== "set") this.fail("unrecognized escape sequence");
      // A single-character escape can bound a range: hex escapes (\xHH, \x{…}, \uHHHH, \u{…}, \U…),
      // \n \t \r \f \v \a, and escaped punctuation. The bound is the code point the escape names.
      const text = this.p.slice(before, this.i);
      const hex = /^\\[xuU]\{?([0-9A-Fa-f]+)\}?$/.exec(text);
      const ctl: Record<string, number> = { n: 10, t: 9, r: 13, f: 12, v: 11, a: 7 };
      const cp = hex ? parseInt(hex[1]!, 16) : /^\\[ntrfva]$/.test(text) ? ctl[text[1]!]! : /^\\[^A-Za-z0-9]$/.test(text) ? text.charCodeAt(1) : null;
      return { cp, s: n.s };
    }
    this.i++;
    const cp = c.charCodeAt(0);
    return { cp, s: set(bit(cp)) };
  }
}

function lowestBit(b: bigint): number { for (let c = 0; c < 128; c++) if ((b >> BigInt(c)) & 1n) return c; return 0; }

/** Simple case folding of a class (ASCII letters both ways; k/s add their Unicode folds in Unicode mode). */
function foldClass(s: CSet, unicode: boolean): CSet {
  let a = s.a;
  a |= ((s.a & UPPER) << 32n) | ((s.a & LOWER) >> 32n);
  a &= FULL;
  const ks = bit(0x6b) | bit(0x4b) | bit(0x73) | bit(0x53);
  const n = unicode && (a & ks) !== 0n && s.n === NONE ? SOME : s.n;
  return set(a, n as 0 | 1 | 2);
}

export interface ValuesAnalysis {
  /** Why the Rust regex crate refuses the pattern, or null. */
  error: string | null;
  /** Estimated compiled size in bytes (of `^(?:values)$`). */
  sizeBytes: number;
  /** A description of what outside the allowed set some atom can match, or null. */
  outside: string | null;
  /** Accepts arbitrarily long values from a wide class. */
  broad: boolean;
}

/** A branch that is one character or class (no group): regex-syntax merges such alternatives into one class. */
function singleSet(n: Node): (Node & { t: "set" }) | null {
  if (n.t === "set") return n;
  if (n.t === "cat") { const it = n.items.filter((x) => x.t !== "flags"); return it.length === 1 && it[0]!.t === "set" ? it[0]! as Node & { t: "set" } : null; }
  return null;
}

/** Cost of a branch of an alternation: its ASCII literals (top level, or in a group of the branch) cost more than elsewhere (measured). */
function branchCost(n: Node, depth = 0): number {
  if (n.t === "set" && n.cost === COST.lit) return COST.altLit;
  if (n.t === "cat") return n.items.reduce((a, x) => a + branchCost(x, depth), 0);
  if (n.t === "group" && depth === 0) return (n.capture ? COST.capture : 0) + branchCost(n.inner, depth + 1);
  return costOf(n);
}

function costOf(n: Node): number {
  switch (n.t) {
    case "set": return n.cost;
    case "look": return COST.look;
    case "flags": return 0;
    case "cat": return n.items.reduce((a, x) => a + costOf(x), 0);
    case "alt": {
      const singles = n.items.map(singleSet);
      if (singles.every((x) => x !== null)) {
        const sets = singles as (Node & { t: "set" })[];
        const u = ucombine(sets.map((x) => (x.s as CSetU).u ?? (x.s.n !== NONE ? [x.cost, x.cost] as [number, number] : null)));
        const all = sets.reduce((acc, x) => acc | x.s.a, 0n);
        const ascii = COST.cls + COST.clsRange * Math.max(1, asciiRanges(all));
        return u ? Math.max(u[0], ascii) : ascii;
      }
      const plain = n.items.reduce((a, x) => a + costOf(x), 0);
      return Math.max(plain, n.items.reduce((a, x) => a + branchCost(x), 0) + COST.altBase + COST.altBranch * n.items.length);
    }
    case "group": return costOf(n.inner) + (n.capture ? COST.capture : 0);
    case "rep": {
      const inner = costOf(n.inner);
      if (n.min === 0 && n.max === 1) return inner + COST.opt;
      if (n.max === Infinity) return Math.max(1, n.min) * inner + COST.rep;
      return n.min * inner + (n.max - n.min) * (inner + COST.rep);
    }
  }
}

function describe(s: CSet): string | null {
  const bad = s.a & ~ALLOWED & FULL;
  if (bad) {
    const c = lowestBit(bad);
    const shown = c === 32 ? "space" : c === 9 ? "tab" : c === 10 ? "newline" : c < 32 || c === 127 ? `U+${c.toString(16).padStart(4, "0").toUpperCase()}` : `"${String.fromCharCode(c)}"`;
    return `${shown}${popcount(bad) > 1 ? ` (and ${popcount(bad) - 1} more)` : ""}`;
  }
  if (s.n !== NONE) return "non-ASCII characters";
  return null;
}

function walk(n: Node, visit: (s: CSet, rep: { unbounded: boolean }) => void, rep = { unbounded: false }): void {
  switch (n.t) {
    case "set": visit(n.s, rep); return;
    case "look": case "flags": return;
    case "cat": case "alt": for (const x of n.items) walk(x, visit, rep); return;
    case "group": walk(n.inner, visit, rep); return;
    case "rep": walk(n.inner, visit, { unbounded: rep.unbounded || n.max === Infinity || n.max >= 64 }); return;
  }
}

/** Analyse a `values` pattern as hostd compiles it (`^(?:values)$`). */
export function analyzeValues(values: string): ValuesAnalysis {
  let ast: Node;
  try {
    ast = new Parser(`^(?:${values})$`).parse();
  } catch (e) {
    if (e instanceof ParseError) return { error: e.message, sizeBytes: 0, outside: null, broad: false };
    throw e;
  }
  let outside: string | null = null;
  let broad = false;
  walk(ast, (s, rep) => {
    if (!outside) outside = describe(s);
    if (rep.unbounded && popcount(s.a & ALLOWED) >= 20) broad = true;
  });
  return { error: null, sizeBytes: costOf(ast) + 64, outside, broad };
}
