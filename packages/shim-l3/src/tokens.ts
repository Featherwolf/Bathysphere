// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The marker scanner (anchors/README.md "Markers"): code lookups match tokens, never raw text.
//
// - a string literal, or a text segment of a template literal, is compared by its decoded value
//   ("x", 'x', `x` and "\x78" are the same marker);
// - `contains` markers are substrings of such a value;
// - `props` markers are identifier or property-name tokens outside strings, comments and
//   regular-expression literals.
//
// The scanner follows compat-ci's (tools/compat-ci/bathys_compat/jsscan.py, jsindex.py): the
// same escape decoding, the same "is this `/` a regex" rule, unterminated strings ending at
// their line. It never evaluates anything and has no recursion (template nesting uses a stack),
// so hostile or huge input only costs time, which the caller bounds.

/** What a set of lookups looks for. */
export interface Want {
  /** Exact decoded string values (strings, notStrings). */
  values: ReadonlySet<string>;
  /** Substrings of decoded string values. */
  contains: readonly string[];
  /** Identifier / property-name tokens (props, notProps, members). */
  idents: ReadonlySet<string>;
}

/** The markers found in one source: `s:<value>`, `c:<substring>`, `p:<ident>`. */
export type Hits = Set<string>;

export const hitKey = {
  string: (v: string): string => `s:${v}`,
  contains: (v: string): string => `c:${v}`,
  prop: (v: string): string => `p:${v}`,
};

const SIMPLE_ESC: Record<string, string> = { n: "\n", r: "\r", t: "\t", b: "\b", f: "\f", v: "\v" };
const HEX = /^[0-9A-Fa-f]+$/;

/** The value of a string literal body (`\x41`, `A`, `\u{41}`, legacy octal, line continuations). */
export function decodeString(body: string): string {
  if (!body.includes("\\")) return body;
  let out = "";
  const n = body.length;
  let i = 0;
  while (i < n) {
    const c = body[i]!;
    if (c !== "\\" || i + 1 >= n) {
      out += c;
      i++;
      continue;
    }
    const d = body[i + 1]!;
    if (d === "x" && body.length >= i + 4 && HEX.test(body.slice(i + 2, i + 4))) {
      out += String.fromCharCode(parseInt(body.slice(i + 2, i + 4), 16));
      i += 4;
    } else if (d === "u" && body[i + 2] === "{") {
      const close = body.indexOf("}", i + 3);
      const hx = close > 0 ? body.slice(i + 3, close) : "";
      if (hx && HEX.test(hx) && parseInt(hx, 16) <= 0x10ffff) {
        out += String.fromCodePoint(parseInt(hx, 16));
        i = close + 1;
      } else {
        out += "u";
        i += 2;
      }
    } else if (d === "u" && body.length >= i + 6 && HEX.test(body.slice(i + 2, i + 6))) {
      out += String.fromCharCode(parseInt(body.slice(i + 2, i + 6), 16));
      i += 6;
    } else if (d >= "0" && d <= "7") {
      const m = /^(?:[0-3][0-7]{0,2}|[4-7][0-7]?)/.exec(body.slice(i + 1, i + 4))!;
      out += String.fromCharCode(parseInt(m[0], 8));
      i += 1 + m[0].length;
    } else if (d === "\r") {
      i += body[i + 2] === "\n" ? 3 : 2;
    } else if (d === "\n" || d === " " || d === " ") {
      i += 2;
    } else {
      out += SIMPLE_ESC[d] ?? d;
      i += 2;
    }
  }
  return out;
}

const REGEX_AFTER_PUNCT = new Set("(,=:[!&|?{};+-*%<>~^".split(""));
const REGEX_AFTER_WORD = new Set(["return", "typeof", "instanceof", "in", "of", "new", "delete", "void", "throw", "case", "do", "else", "yield", "await"]);

function isIdStart(c: number): boolean {
  return (c >= 65 && c <= 90) || (c >= 97 && c <= 122) || c === 95 || c === 36 || c >= 0x80;
}
function isIdPart(c: number): boolean {
  return isIdStart(c) || (c >= 48 && c <= 57);
}

/** Index after a quoted string starting at `i` (a raw newline ends an unterminated one). */
function skipQuoted(src: string, i: number, end: number): { next: number; bodyEnd: number } {
  const q = src.charCodeAt(i);
  let j = i + 1;
  while (j < end) {
    const c = src.charCodeAt(j);
    if (c === 92) {
      j += 2;
      continue;
    }
    if (c === q) return { next: j + 1, bodyEnd: j };
    if (c === 10) return { next: j, bodyEnd: j };
    j++;
  }
  return { next: end, bodyEnd: end };
}

/** Index after a regex literal starting at the `/` at `i`, or -1 when it is not one. */
function skipRegex(src: string, i: number, end: number): number {
  let j = i + 1;
  let inClass = false;
  while (j < end) {
    const c = src.charCodeAt(j);
    if (c === 92) {
      j += 2;
      continue;
    }
    if (c === 10) return -1;
    if (inClass) {
      if (c === 93) inClass = false;
    } else if (c === 91) inClass = true;
    else if (c === 47) {
      j++;
      while (j < end && isIdPart(src.charCodeAt(j))) j++;
      return j;
    }
    j++;
  }
  return -1;
}

/** Receives a source's tokens from {@link lex}. */
export interface Sink {
  /** A string literal or template text segment (raw body) and the token before it. */
  str(raw: string, prevChar: string, prevWord: string): void;
  /** An identifier or property-name token. */
  ident(word: string): void;
}

/**
 * The lexer: strings, template text (with `${}` nesting on a stack), comments, regex literals,
 * identifiers. `limit` bounds the characters read (Steam's largest chunks are ~15 MB).
 */
export function lex(src: string, sink: Sink, limit = 64 * 1024 * 1024): void {
  const end = Math.min(src.length, limit);
  // Template nesting: each entry is the brace depth at which a `${` opened.
  const tpl: number[] = [];
  let depth = 0;
  let last = "(";
  let lastWord = "";
  let j = 0;
  const readTemplateText = (): void => {
    // At the char after "`" or after the "}" closing a "${": read text up to "`" or "${".
    const pc = last;
    const pw = lastWord;
    let k = j;
    while (k < end) {
      const c = src.charCodeAt(k);
      if (c === 92) {
        k += 2;
        continue;
      }
      if (c === 96) {
        sink.str(src.slice(j, k), pc, pw);
        j = k + 1;
        last = '"';
        lastWord = "";
        return;
      }
      if (c === 36 && src.charCodeAt(k + 1) === 123) {
        sink.str(src.slice(j, k), pc, pw);
        tpl.push(depth);
        depth++;
        j = k + 2;
        last = "{";
        lastWord = "";
        return;
      }
      k++;
    }
    sink.str(src.slice(j, Math.min(k, end)), pc, pw);
    j = end;
  };
  while (j < end) {
    const c = src.charCodeAt(j);
    if (c === 32 || c === 9 || c === 10 || c === 13) {
      j++;
      continue;
    }
    const nx = src.charCodeAt(j + 1);
    if (c === 47 && nx === 47) {
      const e = src.indexOf("\n", j);
      j = e < 0 ? end : e;
      continue;
    }
    if (c === 47 && nx === 42) {
      const e = src.indexOf("*/", j + 2);
      j = e < 0 ? end : e + 2;
      continue;
    }
    if (c === 34 || c === 39) {
      const r = skipQuoted(src, j, end);
      sink.str(src.slice(j + 1, r.bodyEnd), last, lastWord);
      j = r.next;
      last = '"';
      lastWord = "";
      continue;
    }
    if (c === 96) {
      j++;
      readTemplateText();
      continue;
    }
    if (c === 47 && (REGEX_AFTER_PUNCT.has(last) || (last === "a" && REGEX_AFTER_WORD.has(lastWord)))) {
      const r = skipRegex(src, j, end);
      if (r >= 0) {
        j = r;
        last = '"';
        lastWord = "";
        continue;
      }
    }
    if ((c === 43 || c === 45) && nx === c) {
      // ++ / --: postfix after an operand (a following `/` divides), prefix otherwise.
      last = (last === "a" && !REGEX_AFTER_WORD.has(lastWord)) || last === '"' || last === ")" || last === "]" ? ")" : String.fromCharCode(c);
      lastWord = "";
      j += 2;
      continue;
    }
    if (isIdPart(c)) {
      let k = j + 1;
      while (k < end && isIdPart(src.charCodeAt(k))) k++;
      const w = src.slice(j, k);
      if (isIdStart(c)) sink.ident(w);
      last = "a";
      lastWord = w;
      j = k;
      continue;
    }
    if (c === 123 || c === 40 || c === 91) depth++;
    else if (c === 125 || c === 41 || c === 93) {
      depth--;
      if (c === 125 && tpl.length && tpl[tpl.length - 1] === depth) {
        tpl.pop();
        j++;
        readTemplateText();
        continue;
      }
    }
    last = String.fromCharCode(c);
    lastWord = "";
    j++;
  }
}

/** Scan `src` for the markers in `want`. */
export function scan(src: string, want: Want, limit?: number): Hits {
  const hits: Hits = new Set();
  const contains = want.contains;
  lex(
    src,
    {
      str(raw) {
        if (raw.length > 4096 && contains.length === 0) return;
        const v = decodeString(raw);
        if (want.values.has(v)) hits.add(hitKey.string(v));
        for (const c of contains) if (v.includes(c)) hits.add(hitKey.contains(c));
      },
      ident(w) {
        if (want.idents.has(w)) hits.add(hitKey.prop(w));
      },
    },
    limit,
  );
  return hits;
}

/** The markers of a `find` (positive and negative), as hit keys. */
export interface MarkerSet {
  pos: string[];
  neg: string[];
}

export function markerSet(f: { strings?: string[]; contains?: string[]; props?: string[]; notStrings?: string[]; notProps?: string[] }): MarkerSet {
  return {
    pos: [...(f.strings ?? []).map(hitKey.string), ...(f.contains ?? []).map(hitKey.contains), ...(f.props ?? []).map(hitKey.prop)],
    neg: [...(f.notStrings ?? []).map(hitKey.string), ...(f.notProps ?? []).map(hitKey.prop)],
  };
}

/** Every positive marker found and no negative one. */
export function holds(h: Hits, m: MarkerSet): boolean {
  for (const k of m.pos) if (!h.has(k)) return false;
  for (const k of m.neg) if (h.has(k)) return false;
  return true;
}

/** A Want covering several marker sets. */
export function wantOf(sets: MarkerSet[]): Want {
  const values = new Set<string>();
  const contains: string[] = [];
  const idents = new Set<string>();
  for (const s of sets) {
    for (const k of [...s.pos, ...s.neg]) {
      const v = k.slice(2);
      if (k.startsWith("s:")) values.add(v);
      else if (k.startsWith("c:")) {
        if (!contains.includes(v)) contains.push(v);
      } else idents.add(v);
    }
  }
  return { values, contains, idents };
}
