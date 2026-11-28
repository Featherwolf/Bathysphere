// SPDX-License-Identifier: GPL-2.0-or-later
// Small SemVer 2.0 parser and range matcher for manifest `version` and `api` (§3.2), ported from the
// grammar of the Rust `semver` crate (1.0.x, src/parse.rs) that bathys-proto uses: a version is
// MAJOR.MINOR.PATCH (no leading zeros, each at most u64::MAX) with optional pre-release (numeric
// identifiers without leading zeros) and build metadata; a range is up to 32 comma-separated
// comparators, each `[op] major[.minor[.patch[-pre][+build]]]` where op is = > >= < <= ~ ^ and a
// missing op means ^. `*`, `x` or `X` may stand for minor and patch (never for major, and never
// after an operator other than the default), a lone `*` is the whole range, and pre-release or build
// parts need a full major.minor.patch. npm-only forms (`||`, hyphen ranges, space-separated
// comparators, a leading `v`, `~>`) are not valid manifest ranges.

export interface SemVer {
  major: number;
  minor: number;
  patch: number;
  prerelease: string[];
}

const U64_MAX = (1n << 64n) - 1n;

/** semver `numeric_identifier`: digits without a leading zero, at most u64::MAX. Returns [value, rest] or null. */
function numericId(s: string): [number, string] | null {
  const m = /^\d+/.exec(s);
  if (!m) return null;
  if (m[0].length > 1 && m[0][0] === "0") return null;
  if (BigInt(m[0]) > U64_MAX) return null;
  return [Number(m[0]), s.slice(m[0].length)];
}

/**
 * semver `identifier` for a pre-release (`pre`) or build part: dot-separated non-empty segments of
 * [0-9A-Za-z-]; in a pre-release a numeric segment has no leading zero. Returns [segments, rest] or null.
 */
function identifierPart(s: string, pre: boolean): [string[], string] | null {
  const m = /^[0-9A-Za-z-]*(?:\.[0-9A-Za-z-]*)*/.exec(s)!;
  const segs = m[0].split(".");
  if (segs.some((x) => x === "")) return null;
  if (pre && segs.some((x) => /^\d+$/.test(x) && x.length > 1 && x[0] === "0")) return null;
  return [segs, s.slice(m[0].length)];
}

export function parseSemver(s: string): SemVer | null {
  const ma = numericId(s);
  if (!ma || !ma[1].startsWith(".")) return null;
  const mi = numericId(ma[1].slice(1));
  if (!mi || !mi[1].startsWith(".")) return null;
  const pa = numericId(mi[1].slice(1));
  if (!pa) return null;
  let rest = pa[1];
  let prerelease: string[] = [];
  if (rest.startsWith("-")) {
    const p = identifierPart(rest.slice(1), true);
    if (!p) return null;
    [prerelease, rest] = p;
  }
  if (rest.startsWith("+")) {
    const b = identifierPart(rest.slice(1), false);
    if (!b) return null;
    rest = b[1];
  }
  if (rest !== "") return null;
  return { major: ma[0], minor: mi[0], patch: pa[0], prerelease };
}

export function compareSemver(a: SemVer, b: SemVer): number {
  for (const k of ["major", "minor", "patch"] as const) if (a[k] !== b[k]) return a[k] < b[k] ? -1 : 1;
  if (!a.prerelease.length && !b.prerelease.length) return 0;
  if (!a.prerelease.length) return 1;
  if (!b.prerelease.length) return -1;
  for (let i = 0; i < Math.max(a.prerelease.length, b.prerelease.length); i++) {
    const x = a.prerelease[i], y = b.prerelease[i];
    if (x === undefined) return -1;
    if (y === undefined) return 1;
    if (x === y) continue;
    const xn = /^\d+$/.test(x), yn = /^\d+$/.test(y);
    if (xn && yn) return +x < +y ? -1 : 1;
    if (xn) return -1;
    if (yn) return 1;
    return x < y ? -1 : 1;
  }
  return 0;
}

type Cmp = { op: "<" | "<=" | ">" | ">=" | "="; v: SemVer };

/** Partial version like "1", "1.2", "1.x", "*" -> [major, minor, patch] with null for wildcards. */
function partial(s: string): [number | null, number | null, number | null, string[]] | null {
  const t = s.trim();
  if (t === "*" || t.toLowerCase() === "x") return [null, null, null, []];
  const m = /^(0|[1-9]\d*|[xX*])(?:\.(0|[1-9]\d*|[xX*]))?(?:\.(0|[1-9]\d*|[xX*]))?(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/.exec(t);
  if (!m) return null;
  const n = (x: string | undefined) => (x === undefined || /^[xX*]$/.test(x) ? null : +x);
  const maj = n(m[1]), min = n(m[2]), pat = n(m[3]);
  if (maj === null && (min !== null || pat !== null)) return null;
  if (min === null && pat !== null) return null;
  return [maj, min, pat, m[4] ? m[4].split(".") : []];
}

const v = (a: number, b: number, c: number, pre: string[] = []): SemVer => ({ major: a, minor: b, patch: c, prerelease: pre });

function expand(token: string): Cmp[] | null {
  const opm = /^(<=|>=|<|>|=|\^|~>|~)?\s*(.*)$/.exec(token.trim());
  if (!opm) return null;
  const op = opm[1] ?? "";
  const p = partial(opm[2]!);
  if (!p) return null;
  const [maj, min, pat, pre] = p;
  if (maj === null) return op === "<" || op === ">" ? [{ op: "<", v: v(0, 0, 0) }] : [];
  const lo = v(maj, min ?? 0, pat ?? 0, pre);
  switch (op) {
    case "^":
      if (maj > 0 || min === null) return [{ op: ">=", v: lo }, { op: "<", v: v(maj + 1, 0, 0, ["0"]) }];
      if (min > 0 || pat === null) return [{ op: ">=", v: lo }, { op: "<", v: v(0, min + 1, 0, ["0"]) }];
      return [{ op: ">=", v: lo }, { op: "<", v: v(0, 0, pat + 1, ["0"]) }];
    case "~":
    case "~>":
      if (min === null) return [{ op: ">=", v: lo }, { op: "<", v: v(maj + 1, 0, 0, ["0"]) }];
      return [{ op: ">=", v: lo }, { op: "<", v: v(maj, min + 1, 0, ["0"]) }];
    case ">":
      if (min === null) return [{ op: ">=", v: v(maj + 1, 0, 0) }];
      if (pat === null) return [{ op: ">=", v: v(maj, min + 1, 0) }];
      return [{ op: ">", v: lo }];
    case "<":
      return [{ op: "<", v: v(maj, min ?? 0, pat ?? 0, pre.length ? pre : min === null || pat === null ? ["0"] : []) }];
    case ">=":
      return [{ op: ">=", v: lo }];
    case "<=":
      if (min === null) return [{ op: "<", v: v(maj + 1, 0, 0, ["0"]) }];
      if (pat === null) return [{ op: "<", v: v(maj, min + 1, 0, ["0"]) }];
      return [{ op: "<=", v: lo }];
    default:
      if (min === null) return [{ op: ">=", v: lo }, { op: "<", v: v(maj + 1, 0, 0, ["0"]) }];
      if (pat === null) return [{ op: ">=", v: lo }, { op: "<", v: v(maj, min + 1, 0, ["0"]) }];
      return [{ op: "=", v: lo }];
  }
}

const isWild = (c: string | undefined) => c === "*" || c === "x" || c === "X";

/** One semver `comparator` at the start of `s`: [op, partial text for `expand`, rest] or null. */
function comparatorAt(s: string): [string, string, string] | null {
  const opm = /^(>=|<=|=|>|<|~|\^)?/.exec(s)!;
  const op = opm[1] ?? "";
  let t = s.slice(opm[0].length).replace(/^ +/, "");
  const ma = numericId(t);
  if (!ma) return null;
  let text = String(ma[0]);
  t = ma[1];
  let minorWild = false, patch = false;
  if (t.startsWith(".")) {
    t = t.slice(1);
    if (isWild(t[0])) { minorWild = true; text += ".*"; t = t.slice(1); }
    else { const mi = numericId(t); if (!mi) return null; text += `.${mi[0]}`; t = mi[1]; }
    if (t.startsWith(".")) {
      t = t.slice(1);
      if (isWild(t[0])) { text += ".*"; t = t.slice(1); }
      else if (minorWild) return null;
      else { const pa = numericId(t); if (!pa) return null; text += `.${pa[0]}`; t = pa[1]; patch = true; }
    }
  }
  if (patch && t.startsWith("-")) {
    const p = identifierPart(t.slice(1), true);
    if (!p) return null;
    text += `-${p[0].join(".")}`;
    t = p[1];
  }
  if (patch && t.startsWith("+")) {
    const b = identifierPart(t.slice(1), false);
    if (!b) return null;
    t = b[1];
  }
  // A wildcard after an explicit operator (`>=1.*`) keeps that operator, as in the semver crate.
  return [op, text, t.replace(/^ +/, "")];
}

/** Parse a manifest `api` range (Rust semver crate grammar, see above). Returns null if invalid. */
export function parseRange(range: string): Cmp[][] | null {
  if (range.length > 64) return null;
  let t = range.replace(/^ +/, "");
  if (isWild(t[0])) {
    // A lone wildcard is the whole range; anything after it is refused.
    return t.slice(1).replace(/^ +/, "") === "" ? [[]] : null;
  }
  const set: Cmp[] = [];
  for (let n = 0; ; n++) {
    if (n >= 32) return null;
    const c = comparatorAt(t);
    if (!c) return null;
    // No operator: caret, or the crate's Wildcard op (`1.2.*` = 1.2.x) when minor or patch is a wildcard.
    const e = expand((c[0] || (c[1].includes("*") ? "" : "^")) + c[1]);
    if (!e) return null;
    set.push(...e);
    t = c[2];
    if (t === "") break;
    if (!t.startsWith(",")) return null;
    t = t.slice(1).replace(/^ +/, "");
  }
  return [set];
}

export function satisfies(version: string, range: string): boolean {
  const ver = parseSemver(version);
  const r = parseRange(range);
  if (!ver || !r) return false;
  return r.some((set) =>
    set.every(({ op, v: b }) => {
      const c = compareSemver(ver, b);
      return op === "<" ? c < 0 : op === "<=" ? c <= 0 : op === ">" ? c > 0 : op === ">=" ? c >= 0 : c === 0;
    }),
  );
}
